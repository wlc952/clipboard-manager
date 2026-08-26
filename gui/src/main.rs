//! 剪切板管理器桌面应用（egui/eframe，纯 Rust）。
//!
//! 架构：
//! - 后台线程运行 `ClipboardMonitor`，通过 mpsc 通道推送事件；
//! - UI 线程每帧排空通道并刷新列表（`request_repaint` 保证及时重绘）；
//! - 监控参数（间隔/暂停/隐私）放在 `SharedTuning`（Arc<RwLock>），
//!   设置面板可运行时热更新，无需重启；
//! - 所有业务逻辑（去重 / 限额 / 隐私过滤）都在 `clipboard-core`。
//!
//! 交互说明：
//! - `⌘F` 聚焦搜索框；`↑`/`↓` 选择条目；`Enter` 复制选中条目；
//! - 每行提供「复制 / 删除 / 收藏」按钮，双击行也可复制。

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use chrono::{DateTime, Utc};
use clipboard_core::monitor::SharedTuning;
use clipboard_core::{
    ClipboardItem, Config, ConfigManager, Database, HistoryService, HistoryStats, ListFilter,
    PrivacyFilter, RecordOutcome, default_data_dir, monitor,
};
use eframe::egui;

/// 列表一次最多加载的条目数。
const PAGE_LIMIT: usize = 200;

// ---- 主题色 ----
const ACCENT: egui::Color32 = egui::Color32::from_rgb(88, 166, 255);
const SELECTED_ROW_BG: egui::Color32 = egui::Color32::from_rgb(38, 56, 88);
const STAR_YELLOW: egui::Color32 = egui::Color32::from_rgb(245, 166, 35);

/// 提示消息（toast）自动消失的时长（秒）。
const TOAST_SECS: u64 = 4;

fn main() -> eframe::Result<()> {
    env_logger::init();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([460.0, 660.0])
            .with_min_inner_size([400.0, 440.0])
            .with_title("剪切板管理器"),
        ..Default::default()
    };

    eframe::run_native(
        "剪切板管理器",
        options,
        Box::new(|cc| Ok(Box::new(ClipboardApp::new(cc)))),
    )
}

// ---- 监控线程事件 ----

enum MonitorEvent {
    /// 记录了一次内容（新插入或去重命中）。
    Recorded(RecordOutcome),
    /// 监控线程遇到错误。
    Error(String),
}

/// 列表行交互意图：先在渲染中记录、循环结束后执行，避免借用冲突。
enum ListAction {
    Select(usize),
    Copy(usize),
    Delete(usize),
    Favorite(usize, bool),
}

/// 当前视图。
#[derive(PartialEq, Clone, Copy)]
enum View {
    History,
    Settings,
}

// ---- 应用 ----

struct ClipboardApp {
    service: Arc<HistoryService>,
    tuning: SharedTuning,
    rx: Receiver<MonitorEvent>,

    config: Config,
    config_manager: ConfigManager,

    view: View,
    /// 设置视图编辑的草稿，保存时才写回 config 并落盘。
    draft: Config,
    new_ignored_app: String,

    items: Vec<ClipboardItem>,
    stats: HistoryStats,
    query: String,
    favorites_only: bool,
    confirm_clear: bool,
    /// 持久状态文案（监控状态等）。
    status: String,
    /// 短暂的提示消息，数秒后自动消失。
    toast: Option<(String, Instant)>,

    // 键盘导航状态
    selected: usize,
    scroll_to_selection: bool,
    search_focused: bool,
}

impl ClipboardApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_cjk_fonts(&cc.egui_ctx);
        setup_theme(&cc.egui_ctx);

        let config_manager = ConfigManager::default_location().expect("无法定位配置目录");
        let config = config_manager.load().unwrap_or_default();
        let db = Database::new(&default_data_dir()).expect("数据库初始化失败");
        let service = Arc::new(HistoryService::new(Arc::new(db), &config));

        let tuning = monitor::shared_tuning(
            config.general.polling_interval_ms,
            Some(PrivacyFilter::from_config(&config.privacy)),
        );

        let (tx, rx) = mpsc::channel();
        spawn_monitor(cc.egui_ctx.clone(), service.clone(), tuning.clone(), tx);

        let mut app = Self {
            service,
            tuning,
            rx,
            draft: config.clone(),
            config,
            config_manager,
            view: View::History,
            new_ignored_app: String::new(),
            items: Vec::new(),
            stats: HistoryStats::default(),
            query: String::new(),
            favorites_only: false,
            confirm_clear: false,
            status: "正在监控剪切板…".to_string(),
            toast: None,
            selected: 0,
            scroll_to_selection: false,
            search_focused: false,
        };
        app.refresh();
        app
    }

    /// 按当前过滤条件重新加载列表与统计。
    fn refresh(&mut self) {
        let mut filter = ListFilter::recent(PAGE_LIMIT);
        if !self.query.is_empty() {
            filter.query = Some(self.query.clone());
        }
        filter.favorites_only = self.favorites_only;

        match self.service.list(&filter) {
            Ok(items) => self.items = items,
            Err(e) => self.set_toast(format!("加载失败: {}", e)),
        }
        if let Ok(stats) = self.service.stats() {
            self.stats = stats;
        }
        // 选中项越界时收敛。
        if self.items.is_empty() {
            self.selected = 0;
        } else {
            self.selected = self.selected.min(self.items.len() - 1);
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    /// 复制第 `idx` 条到系统剪切板。
    fn copy_index(&mut self, idx: usize) {
        if let Some(item) = self.items.get(idx) {
            if let Some(text) = item.text_content.clone() {
                let preview = item.preview(40).to_string();
                match monitor::write_clipboard_text(&text) {
                    Ok(()) => self.set_toast(format!("已复制: {}", preview)),
                    Err(e) => self.set_toast(format!("复制失败: {}", e)),
                }
            } else {
                self.set_toast("该条目无文本内容");
            }
        }
    }

    fn handle_action(&mut self, action: ListAction) {
        match action {
            ListAction::Select(idx) => {
                self.selected = idx;
            }
            ListAction::Copy(idx) => {
                self.selected = idx;
                self.copy_index(idx);
            }
            ListAction::Delete(idx) => {
                if let Some(item) = self.items.get(idx) {
                    let id = item.id;
                    match self.service.delete(&id) {
                        Ok(_) => self.set_toast("已删除 1 条记录"),
                        Err(e) => self.set_toast(format!("删除失败: {}", e)),
                    }
                    self.refresh();
                }
            }
            ListAction::Favorite(idx, fav) => {
                if let Some(item) = self.items.get(idx) {
                    let id = item.id;
                    if let Err(e) = self.service.set_favorite(&id, fav) {
                        self.set_toast(format!("收藏操作失败: {}", e));
                    }
                    self.refresh();
                }
            }
        }
    }

    /// 保存设置：落盘 + 热更新限额与监控参数。
    fn save_settings(&mut self) {
        // 防御性下限，避免误设 0 导致清空或忙循环。
        self.draft.general.max_history_items = self.draft.general.max_history_items.max(1);
        self.draft.general.max_storage_bytes = self.draft.general.max_storage_bytes.max(1);
        self.draft.general.polling_interval_ms = self.draft.general.polling_interval_ms.max(50);

        self.config = self.draft.clone();
        if let Err(e) = self.config_manager.save(&self.config) {
            self.set_toast(format!("保存配置失败: {}", e));
            return;
        }

        // 热应用：历史限额。
        self.service.set_limits(
            self.config.general.max_history_items,
            self.config.general.max_storage_bytes,
        );
        // 热应用：轮询间隔 + 隐私过滤。
        {
            let mut t = self.tuning.write().unwrap();
            t.interval_ms = self.config.general.polling_interval_ms;
            t.privacy = Some(PrivacyFilter::from_config(&self.config.privacy));
        }

        self.set_toast("设置已保存并生效");
        self.view = View::History;
        self.refresh();
    }
}

impl eframe::App for ClipboardApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // 排空监控事件。
        let mut dirty = false;
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                MonitorEvent::Recorded(outcome) => {
                    dirty = true;
                    match outcome {
                        RecordOutcome::Inserted(_) => self.set_toast("已记录新条目"),
                        RecordOutcome::Deduplicated(_) => {
                            self.set_toast("重复内容，仅更新最近使用时间")
                        }
                        RecordOutcome::SkippedEmpty => {}
                    }
                }
                MonitorEvent::Error(e) => self.set_toast(e),
            }
        }
        if dirty {
            self.refresh();
        }

        // toast 超时自动消失。
        if let Some((_, at)) = &self.toast
            && at.elapsed().as_secs() >= TOAST_SECS
        {
            self.toast = None;
        }

        // 底部状态栏（两个视图共用）。
        egui::Panel::bottom("status").show(root, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "共 {} 条 · {} · ★ {} · 📌 {}",
                        self.stats.total_items,
                        format_bytes(self.stats.total_bytes),
                        self.stats.favorite_items,
                        self.stats.pinned_items,
                    ))
                    .small()
                    .weak(),
                );
                let right = match &self.toast {
                    Some((msg, _)) => msg.clone(),
                    None => self.status.clone(),
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(right).small().weak());
                });
            });
        });

        match self.view {
            View::History => self.history_view(root),
            View::Settings => self.settings_view(root),
        }

        // 清空确认对话框。
        if self.confirm_clear {
            egui::Window::new("确认清空")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(root.ctx(), |ui| {
                    ui.label("确定要清空全部剪切板历史吗？\n此操作不可撤销。");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new("确认清空")
                                    .fill(egui::Color32::from_rgb(220, 70, 60)),
                            )
                            .clicked()
                        {
                            match self.service.clear() {
                                Ok(n) => self.set_toast(format!("已清空 {} 条记录", n)),
                                Err(e) => self.set_toast(format!("清空失败: {}", e)),
                            }
                            self.confirm_clear = false;
                            self.refresh();
                        }
                        if ui.button("取消").clicked() {
                            self.confirm_clear = false;
                        }
                    });
                });
        }
    }
}

// ---- 历史视图 ----

impl ClipboardApp {
    fn history_view(&mut self, root: &mut egui::Ui) {
        // 读取键盘输入（↑↓ 导航 / Enter 复制 / ⌘F 聚焦搜索 / Esc 清空搜索）。
        let (go_down, go_up, copy_sel, focus_search, escape) = root.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::Enter),
                i.modifiers.command && i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::Escape),
            )
        });

        // 搜索框未聚焦时才做列表导航，避免和文本编辑抢按键。
        if !self.search_focused && !self.items.is_empty() {
            if go_down {
                self.selected = (self.selected + 1).min(self.items.len() - 1);
                self.scroll_to_selection = true;
            }
            if go_up {
                self.selected = self.selected.saturating_sub(1);
                self.scroll_to_selection = true;
            }
            if copy_sel {
                self.copy_index(self.selected);
            }
        }
        if escape && !self.query.is_empty() {
            self.query.clear();
            self.refresh();
        }

        egui::Panel::top("toolbar").show(root, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("🔍");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("搜索剪切板历史…  (⌘F)")
                        .vertical_align(egui::Align::Center)
                        .desired_width(f32::INFINITY),
                );
                if resp.changed() {
                    self.refresh();
                }
                if focus_search {
                    resp.request_focus();
                }
                self.search_focused = resp.has_focus();
            });
            ui.horizontal(|ui| {
                if ui
                    .toggle_value(&mut self.favorites_only, "★ 只看收藏")
                    .changed()
                {
                    self.refresh();
                }

                let mut paused = self.tuning.read().unwrap().paused;
                if ui.checkbox(&mut paused, "暂停监控").changed() {
                    self.tuning.write().unwrap().paused = paused;
                    self.status = if paused {
                        "监控已暂停".to_string()
                    } else {
                        "正在监控剪切板…".to_string()
                    };
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⚙ 设置").clicked() {
                        self.draft = self.config.clone();
                        self.new_ignored_app.clear();
                        self.view = View::Settings;
                    }
                    if ui.button("清空").clicked() {
                        self.confirm_clear = true;
                    }
                });
            });
            ui.add_space(2.0);
        });

        let mut action: Option<ListAction> = None;
        egui::CentralPanel::default().show(root, |ui| {
            if self.items.is_empty() {
                self.empty_state(ui);
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    for (idx, item) in self.items.iter().enumerate() {
                        row_ui(
                            ui,
                            item,
                            idx,
                            self.selected,
                            self.scroll_to_selection,
                            &mut action,
                        );
                        ui.add_space(4.0);
                    }
                    ui.add_space(8.0);
                });
        });
        self.scroll_to_selection = false;
        if let Some(a) = action {
            self.handle_action(a);
        }
    }

    fn empty_state(&self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(64.0);
            ui.label(egui::RichText::new("📋").size(40.0));
            ui.add_space(10.0);
            if self.query.is_empty() && !self.favorites_only {
                ui.label(egui::RichText::new("还没有历史记录").strong());
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("复制任意文本后会自动出现在这里")
                        .weak()
                        .small(),
                );
            } else {
                ui.label(egui::RichText::new("没有匹配的记录").strong());
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("换个关键词或筛选条件试试")
                        .weak()
                        .small(),
                );
            }
        });
    }

    fn settings_view(&mut self, root: &mut egui::Ui) {
        egui::Panel::top("settings_toolbar").show(root, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("← 返回").clicked() {
                    self.view = View::History;
                }
                ui.label(egui::RichText::new("设置").strong());
            });
            ui.add_space(2.0);
        });

        egui::CentralPanel::default().show(root, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    ui.heading("通用");
                    ui.add_space(4.0);

                    ui.horizontal(|ui| {
                        ui.label("历史记录数量上限");
                        ui.add(
                            egui::DragValue::new(&mut self.draft.general.max_history_items)
                                .range(1..=100000),
                        );
                    });

                    ui.horizontal(|ui| {
                        ui.label("存储容量上限 (MB)");
                        let mut mb =
                            self.draft.general.max_storage_bytes as f64 / (1024.0 * 1024.0);
                        if ui
                            .add(
                                egui::DragValue::new(&mut mb)
                                    .range(1.0..=10240.0)
                                    .speed(1.0),
                            )
                            .changed()
                        {
                            self.draft.general.max_storage_bytes = (mb * 1024.0 * 1024.0) as u64;
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label("轮询间隔 (毫秒)");
                        ui.add(
                            egui::DragValue::new(&mut self.draft.general.polling_interval_ms)
                                .range(50..=10000),
                        );
                    });

                    ui.add_space(12.0);
                    ui.heading("隐私：忽略的应用");
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("这些应用复制的内容不会被记录（支持 * 通配符）")
                            .small()
                            .weak(),
                    );
                    ui.add_space(4.0);

                    let mut remove_idx: Option<usize> = None;
                    for (i, app) in self.draft.privacy.ignored_apps.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(format!("• {}", app));
                            if ui.button("删除").clicked() {
                                remove_idx = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove_idx {
                        self.draft.privacy.ignored_apps.remove(i);
                    }
                    if self.draft.privacy.ignored_apps.is_empty() {
                        ui.label(egui::RichText::new("（忽略列表为空）").weak().small());
                    }

                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_ignored_app)
                                .hint_text("如 com.example.app 或 com.foo.*")
                                .vertical_align(egui::Align::Center)
                                .desired_width(240.0),
                        );
                        if ui.button("添加").clicked() && !self.new_ignored_app.trim().is_empty()
                        {
                            self.draft
                                .privacy
                                .ignored_apps
                                .push(self.new_ignored_app.trim().to_string());
                            self.new_ignored_app.clear();
                        }
                    });

                    ui.add_space(16.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(egui::Button::new("保存并生效").fill(ACCENT))
                            .clicked()
                        {
                            self.save_settings();
                        }
                        if ui.button("取消").clicked() {
                            self.view = View::History;
                        }
                    });
                    ui.add_space(8.0);
                });
        });
    }
}

// ---- 列表行渲染 ----

fn row_ui(
    ui: &mut egui::Ui,
    item: &ClipboardItem,
    idx: usize,
    selected: usize,
    scroll_to_selection: bool,
    action: &mut Option<ListAction>,
) {
    let is_selected = idx == selected;

    let mut frame = egui::Frame::new()
        .fill(if is_selected {
            SELECTED_ROW_BG
        } else {
            egui::Color32::TRANSPARENT
        })
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(10, 6));
    if is_selected {
        frame = frame.stroke(egui::Stroke::new(1.0, ACCENT));
    }

    let inner = frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            // 收藏按钮。
            let star = if item.is_favorite { "★" } else { "☆" };
            let star_color = if item.is_favorite {
                STAR_YELLOW
            } else {
                egui::Color32::GRAY
            };
            if ui
                .add(egui::Button::new(egui::RichText::new(star).color(star_color)).frame(false))
                .on_hover_text(if item.is_favorite {
                    "取消收藏"
                } else {
                    "收藏"
                })
                .clicked()
            {
                *action = Some(ListAction::Favorite(idx, !item.is_favorite));
            }

            // 内容预览 + 元信息。
            ui.vertical(|ui| {
                let pin = if item.pinned { "📌 " } else { "" };
                let preview = item.preview(120);
                let text = if preview.is_empty() {
                    "(无文本内容)"
                } else {
                    preview
                };
                ui.label(
                    egui::RichText::new(format!("{} {}{}", item.content_type.icon(), pin, text))
                        .strong(),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {} · {}",
                        format_bytes(item.byte_size),
                        short_app(item.source_app.as_deref()),
                        relative_time(&item.created_at),
                    ))
                    .small()
                    .weak(),
                );
            });

            // 右侧操作按钮：复制 + 删除。
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(egui::Button::new(egui::RichText::new("删除").small()).frame(false))
                    .on_hover_text("删除该条目")
                    .clicked()
                {
                    *action = Some(ListAction::Delete(idx));
                }
                if ui
                    .add(egui::Button::new(egui::RichText::new("复制").small()).frame(false))
                    .on_hover_text("复制到剪切板")
                    .clicked()
                {
                    *action = Some(ListAction::Copy(idx));
                }
            });
        });

        // 键盘导航时把选中行滚动到可见区域中央。
        if is_selected && scroll_to_selection {
            ui.scroll_to_cursor(Some(egui::Align::Center));
        }
    });

    let resp = inner
        .response
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *action = Some(ListAction::Select(idx));
    }
    if resp.double_clicked() {
        *action = Some(ListAction::Copy(idx));
    }
}

// ---- 监控线程 ----

fn spawn_monitor(
    ctx: egui::Context,
    service: Arc<HistoryService>,
    tuning: SharedTuning,
    tx: Sender<MonitorEvent>,
) {
    let handle = std::thread::Builder::new()
        .name("clipboard-monitor".into())
        .spawn(move || {
            let source = match monitor::ArboardSource::new() {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(MonitorEvent::Error(format!("无法访问剪切板: {}", e)));
                    return;
                }
            };

            let mut poller = monitor::ClipboardMonitor::new(
                Box::new(source),
                monitor::default_resolver(),
                tuning,
            );

            poller.run(move |item| {
                let outcome = service.record(item)?;
                let _ = tx.send(MonitorEvent::Recorded(outcome));
                ctx.request_repaint();
                Ok(())
            });
        });

    if let Err(e) = handle {
        log::error!("启动监控线程失败: {}", e);
    }
}

// ---- 主题 ----

/// 自定义深色主题：配色、圆角、间距、字号，替代默认外观。
fn setup_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = egui::Color32::from_rgb(26, 27, 31);
        v.window_fill = egui::Color32::from_rgb(22, 23, 26);
        v.extreme_bg_color = egui::Color32::from_rgb(18, 19, 22);
        v.code_bg_color = egui::Color32::from_rgb(36, 38, 44);
        v.window_corner_radius = egui::CornerRadius::same(12);
        v.weak_text_color = Some(egui::Color32::from_rgb(145, 148, 156));
        v.selection.bg_fill = egui::Color32::from_rgb(54, 84, 130);
        v.selection.stroke.color = ACCENT;

        let corner = egui::CornerRadius::same(8);
        v.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(34, 36, 42);
        v.widgets.noninteractive.corner_radius = corner;
        v.widgets.inactive.bg_fill = egui::Color32::from_rgb(46, 48, 56);
        v.widgets.inactive.corner_radius = corner;
        v.widgets.hovered.bg_fill = egui::Color32::from_rgb(58, 61, 70);
        v.widgets.hovered.corner_radius = corner;
        v.widgets.active.bg_fill = ACCENT;
        v.widgets.active.corner_radius = corner;
        v.widgets.open.bg_fill = egui::Color32::from_rgb(46, 48, 56);
        v.widgets.open.corner_radius = corner;

        let sp = &mut s.spacing;
        sp.item_spacing = egui::Vec2::new(8.0, 8.0);
        sp.button_padding = egui::Vec2::new(10.0, 5.0);
        sp.window_margin = egui::Margin::symmetric(10, 10);

        // 字号微调，提升可读性。
        s.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(18.0, egui::FontFamily::Proportional),
        );
        s.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
        );
        s.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
        );
        s.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(12.0, egui::FontFamily::Proportional),
        );
    });
}

// ---- 字体 ----

/// 加载中文字体；egui 默认字体不含 CJK 字形，中文会显示为方框。
///
/// 同时通过 `FontTweak.y_offset_factor` 把字形整体下移一点：CJK 字体的行盒
/// 较高（约 1.5em），而汉字墨迹主要挂在基线上方，导致文字在按钮/输入框里
/// 视觉上偏上。下移约 0.20em 后墨迹在框内垂直居中（经无窗口探针实测校准）。
fn setup_cjk_fonts(ctx: &egui::Context) {
    /// 字形垂直居中补偿：正值 = 整体下移（按字号比例）。
    const CJK_Y_OFFSET_FACTOR: f32 = 0.20;

    const CANDIDATES: &[&str] = &[
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/System/Library/Fonts/STHeiti Medium.ttc",
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    ];

    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let mut fonts = egui::FontDefinitions::default();
        let mut data = egui::FontData::from_owned(bytes);
        data.tweak.y_offset_factor = CJK_Y_OFFSET_FACTOR;
        fonts.font_data.insert("cjk".to_owned(), data.into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "cjk".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .push("cjk".to_owned());
        ctx.set_fonts(fonts);
        log::info!("已加载中文字体: {}", path);
        return;
    }
    log::warn!("未找到可用的中文字体，中文可能显示为方框");
}

// ---- 展示辅助 ----

fn short_app(source: Option<&str>) -> String {
    match source {
        Some(s) => s.rsplit('.').next().unwrap_or(s).to_string(),
        None => "未知来源".to_string(),
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{}B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1}KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1}MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn relative_time(dt: &DateTime<Utc>) -> String {
    let duration = Utc::now().signed_duration_since(*dt);
    if duration.num_seconds() < 60 {
        "刚刚".to_string()
    } else if duration.num_minutes() < 60 {
        format!("{}分钟前", duration.num_minutes())
    } else if duration.num_hours() < 24 {
        format!("{}小时前", duration.num_hours())
    } else {
        format!("{}天前", duration.num_days())
    }
}
