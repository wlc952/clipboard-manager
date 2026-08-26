//! 剪切板管理器 CLI —— `clipboard-core` 的薄壳。
//!
//! 与 MVP 的差异：命令处理不再内嵌业务逻辑，全部委托给核心库的
//! `HistoryService` / `ClipboardMonitor`，CLI 只负责参数解析与输出排版。

use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use clipboard_core::{
    ClipboardItem, Config, ConfigManager, Database, HistoryService, ItemSummary, ListFilter,
    ListOrder, PrivacyFilter, RecordOutcome, default_data_dir, monitor,
};
use uuid::Uuid;

#[derive(Parser)]
#[command(name = "clipboard-manager", about = "macOS 剪切板历史管理器", version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// 列出最近的剪切板历史
    #[command(alias = "ls")]
    List {
        /// 返回条数上限
        #[arg(short, long, default_value = "20")]
        limit: usize,
        /// 关键字过滤
        #[arg(short, long)]
        query: Option<String>,
        /// 仅显示收藏
        #[arg(short, long)]
        favorites: bool,
        /// 排序：created（创建时间）/ used（最近使用）
        #[arg(long, default_value = "created")]
        order: String,
    },

    /// 按关键字搜索
    Search {
        /// 关键字
        query: String,
        #[arg(short, long, default_value = "20")]
        limit: usize,
    },

    /// 启动剪切板监控（Ctrl-C 停止）
    Monitor,

    /// 读取当前剪切板内容并保存
    Read,

    /// 清空所有剪切板历史
    Clear,

    /// 删除指定条目
    #[command(alias = "rm")]
    Remove {
        /// 条目 ID（可只写前 8 位）
        id: String,
    },

    /// 查看某条记录的详细信息
    Get {
        /// 条目 ID（可只写前 8 位）
        id: String,
    },

    /// 收藏 / 取消收藏
    Favorite {
        id: String,
        /// 取消收藏
        #[arg(long)]
        off: bool,
    },

    /// 固定 / 取消固定（固定条目不被限额清理）
    Pin {
        id: String,
        /// 取消固定
        #[arg(long)]
        off: bool,
    },

    /// 统计信息
    Stats,

    /// 导出全部历史到 JSON 文件
    Export {
        /// 目标文件路径
        path: String,
    },

    /// 从 JSON 文件导入历史（自动去重）
    Import {
        /// 源文件路径
        path: String,
    },

    /// 配置管理
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// 打印当前配置
    Show,
    /// 打印配置文件路径
    Path,
    /// 写入默认配置
    Init,
}

/// 命令上下文：持有核心服务对象。
struct Ctx {
    service: HistoryService,
    config: Config,
    config_manager: ConfigManager,
}

impl Ctx {
    fn new() -> Result<Self> {
        let config_manager = ConfigManager::default_location()?;
        let config = config_manager.load()?;
        let db = Database::new(&default_data_dir())?;
        let service = HistoryService::new(Arc::new(db), &config);
        Ok(Self {
            service,
            config,
            config_manager,
        })
    }
}

fn main() {
    env_logger::init();
    if let Err(e) = run() {
        eprintln!("错误: {}", e);
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let ctx = Ctx::new()?;

    match cli.command {
        Commands::List {
            limit,
            query,
            favorites,
            order,
        } => cmd_list(&ctx, limit, query, favorites, &order),
        Commands::Search { query, limit } => cmd_search(&ctx, &query, limit),
        Commands::Monitor => cmd_monitor(&ctx),
        Commands::Read => cmd_read(&ctx),
        Commands::Clear => cmd_clear(&ctx),
        Commands::Remove { id } => cmd_remove(&ctx, &id),
        Commands::Get { id } => cmd_get(&ctx, &id),
        Commands::Favorite { id, off } => cmd_favorite(&ctx, &id, !off),
        Commands::Pin { id, off } => cmd_pin(&ctx, &id, !off),
        Commands::Stats => cmd_stats(&ctx),
        Commands::Export { path } => cmd_export(&ctx, &path),
        Commands::Import { path } => cmd_import(&ctx, &path),
        Commands::Config { action } => cmd_config(&ctx, action),
    }
}

// ---- 命令实现 ----

fn cmd_list(
    ctx: &Ctx,
    limit: usize,
    query: Option<String>,
    favorites: bool,
    order: &str,
) -> Result<()> {
    let mut filter = ListFilter::recent(limit);
    filter.query = query;
    filter.favorites_only = favorites;
    filter.order = match order {
        "used" => ListOrder::LastUsedDesc,
        _ => ListOrder::CreatedDesc,
    };

    let items = ctx.service.list(&filter)?;
    if items.is_empty() {
        println!("(剪切板历史为空)");
        return Ok(());
    }

    println!("剪切板历史 (最近 {} 条):", items.len());
    println!("{:-<84}", "");
    for item in &items {
        print_summary_row(item);
    }
    println!("{:-<84}", "");
    println!("共 {} 条记录", items.len());
    Ok(())
}

fn cmd_search(ctx: &Ctx, query: &str, limit: usize) -> Result<()> {
    let items = ctx.service.search(query, limit)?;
    if items.is_empty() {
        println!("(未找到匹配 “{}” 的记录)", query);
        return Ok(());
    }
    println!("搜索 “{}” 命中 {} 条:", query, items.len());
    println!("{:-<84}", "");
    for item in &items {
        print_summary_row(item);
    }
    Ok(())
}

fn cmd_monitor(ctx: &Ctx) -> Result<()> {
    println!("启动剪切板监控 (Ctrl-C 停止)...");
    println!("{:-<50}", "");

    let tuning = monitor::shared_tuning(
        ctx.config.general.polling_interval_ms,
        Some(PrivacyFilter::from_config(&ctx.config.privacy)),
    );

    let mut monitor = monitor::ClipboardMonitor::new(
        Box::new(monitor::ArboardSource::new()?),
        monitor::default_resolver(),
        tuning,
    );

    monitor.run(|item| {
        let preview = item.preview(60).to_string();
        let size = item.byte_size;
        let outcome = ctx.service.record(item)?;
        match outcome {
            RecordOutcome::Inserted(_) => {
                println!(
                    "{}  {}  {}",
                    chrono::Local::now().format("%H:%M:%S"),
                    preview,
                    style_bytes(size)
                );
            }
            RecordOutcome::Deduplicated(id) => {
                println!(
                    "{}  (去重 [{}]) {}",
                    chrono::Local::now().format("%H:%M:%S"),
                    &id.to_string()[..8],
                    preview
                );
            }
            RecordOutcome::SkippedEmpty => {}
        }
        Ok(())
    });
    Ok(())
}

fn cmd_read(ctx: &Ctx) -> Result<()> {
    match monitor::read_clipboard_text()? {
        Some(item) => {
            let preview = item.preview(60).to_string();
            match ctx.service.record(item)? {
                RecordOutcome::Inserted(_) => println!("已保存: {}", preview),
                RecordOutcome::Deduplicated(id) => {
                    println!("(去重 — 已有相同内容 [{}])", &id.to_string()[..8])
                }
                RecordOutcome::SkippedEmpty => println!("剪切板内容为空"),
            }
        }
        None => println!("剪切板中没有文本内容"),
    }
    Ok(())
}

fn cmd_clear(ctx: &Ctx) -> Result<()> {
    let count = ctx.service.clear()?;
    println!("已清空 {} 条记录", count);
    Ok(())
}

fn cmd_remove(ctx: &Ctx, id: &str) -> Result<()> {
    let item = resolve_item(ctx, id)?;
    let removed = ctx.service.delete(&item.id)?;
    if removed > 0 {
        println!("已删除: {}", item.preview(80));
    } else {
        eprintln!("未找到条目: {}", id);
    }
    Ok(())
}

fn cmd_get(ctx: &Ctx, id: &str) -> Result<()> {
    let item = resolve_item(ctx, id)?;
    println!("ID:       {}", item.id);
    println!("类型:     {}", item.content_type.as_str());
    println!("大小:     {} bytes", item.byte_size);
    println!(
        "来源:     {}",
        item.source_app.as_deref().unwrap_or("(未知)")
    );
    println!("收藏:     {}", if item.is_favorite { "是" } else { "否" });
    println!("固定:     {}", if item.pinned { "是" } else { "否" });
    println!("创建:     {}", item.created_at.to_rfc3339());
    println!("最近使用: {}", item.last_used_at.to_rfc3339());
    println!("Hash:     {}", item.content_hash);
    println!("{:-<50}", "");
    if let Some(ref text) = item.text_content {
        println!("{}", text);
    } else {
        println!("(无文本内容)");
    }
    Ok(())
}

fn cmd_favorite(ctx: &Ctx, id: &str, on: bool) -> Result<()> {
    let item = resolve_item(ctx, id)?;
    ctx.service.set_favorite(&item.id, on)?;
    println!(
        "{} [{}]",
        if on { "已收藏" } else { "已取消收藏" },
        &item.id.to_string()[..8]
    );
    Ok(())
}

fn cmd_pin(ctx: &Ctx, id: &str, on: bool) -> Result<()> {
    let item = resolve_item(ctx, id)?;
    ctx.service.set_pinned(&item.id, on)?;
    println!(
        "{} [{}]",
        if on { "已固定" } else { "已取消固定" },
        &item.id.to_string()[..8]
    );
    Ok(())
}

fn cmd_stats(ctx: &Ctx) -> Result<()> {
    let s = ctx.service.stats()?;
    println!("剪切板历史统计:");
    println!("  总条数:   {}", s.total_items);
    println!("  总大小:   {}", style_bytes(s.total_bytes));
    println!("  收藏:     {}", s.favorite_items);
    println!("  固定:     {}", s.pinned_items);
    println!("  数量上限: {}", ctx.config.general.max_history_items);
    println!(
        "  容量上限: {}",
        style_bytes(ctx.config.general.max_storage_bytes)
    );
    Ok(())
}

fn cmd_export(ctx: &Ctx, path: &str) -> Result<()> {
    let json = ctx.service.export_json()?;
    std::fs::write(path, json)?;
    println!("已导出 {} 条记录到 {}", ctx.service.total_count()?, path);
    Ok(())
}

fn cmd_import(ctx: &Ctx, path: &str) -> Result<()> {
    let json =
        std::fs::read_to_string(path).map_err(|e| anyhow::anyhow!("读取 {} 失败: {}", path, e))?;
    let inserted = ctx.service.import_json(&json)?;
    println!("导入完成：新增 {} 条（重复内容已去重）", inserted);
    Ok(())
}

fn cmd_config(ctx: &Ctx, action: ConfigAction) -> Result<()> {
    match action {
        ConfigAction::Show => {
            println!("{}", serde_json::to_string_pretty(&ctx.config)?);
        }
        ConfigAction::Path => {
            println!("{}", ctx.config_manager.path().display());
        }
        ConfigAction::Init => {
            ctx.config_manager.save(&Config::default())?;
            println!("已写入默认配置: {}", ctx.config_manager.path().display());
        }
    }
    Ok(())
}

// ---- 工具函数 ----

/// 按完整 id 或 id 前缀解析条目。
fn resolve_item(ctx: &Ctx, id_or_prefix: &str) -> Result<ClipboardItem> {
    // 先尝试完整 UUID。
    if let Ok(uuid) = Uuid::parse_str(id_or_prefix)
        && let Some(item) = ctx.service.get(&uuid)?
    {
        return Ok(item);
    }
    // 退化为前缀匹配（在最近若干条里找）。
    let items = ctx.service.list(&ListFilter::recent(500))?;
    let mut matches = items
        .into_iter()
        .filter(|i| i.id.to_string().starts_with(id_or_prefix));
    match (matches.next(), matches.next()) {
        (Some(item), None) => Ok(item),
        (Some(_), Some(_)) => {
            anyhow::bail!("ID 前缀 “{}” 匹配到多条记录，请写得更具体", id_or_prefix)
        }
        (None, _) => anyhow::bail!("未找到条目: {}", id_or_prefix),
    }
}

fn print_summary_row(item: &ClipboardItem) {
    let summary = ItemSummary::from(item);
    let age = relative_time(&item.created_at);
    let source = item.source_app.as_deref().unwrap_or("unknown");
    let flags = format!(
        "{}{}",
        if item.is_favorite { "★" } else { " " },
        if item.pinned { "📌" } else { "  " }
    );

    println!(
        "{} {}  {:.<58}  {}  {}  {}",
        flags,
        style_id(&item.id),
        style_preview(&summary.preview),
        style_bytes(item.byte_size),
        style_age(&age),
        style_source(source),
    );
}

fn relative_time(dt: &DateTime<Utc>) -> String {
    let now = Utc::now();
    let duration = now.signed_duration_since(*dt);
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

fn style_id(id: &Uuid) -> String {
    id.to_string()[..8].to_string()
}

fn style_preview(text: &str) -> String {
    text.chars().take(58).collect()
}

fn style_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{:>5}B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:>5.1}K", bytes as f64 / 1024.0)
    } else {
        format!("{:>5.1}M", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn style_age(age: &str) -> String {
    format!("{:>8}", age)
}

fn style_source(source: &str) -> String {
    // 只显示 bundle id 的最后一段，更紧凑。
    let short = source.rsplit('.').next().unwrap_or(source);
    if short.len() > 16 {
        format!("{}…", &short[..15])
    } else {
        short.to_string()
    }
}
