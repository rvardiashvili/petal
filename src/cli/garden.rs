use std::collections::HashSet;
use std::io::{self, Write as IoWrite};
use std::process::Command;
use std::time::Duration;

use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers,
            MouseEvent, MouseEventKind, MouseButton},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};

use crate::db::{self, Plant, Graft};
use crate::adapter::Adapter;
use crate::audit;
use crate::fence;
use crate::config::{self, SoilDef};

// ── Data model ────────────────────────────────────────────────────────────────

struct App {
    soil_defs:     Vec<SoilDef>,
    soils:         Vec<SoilSummary>,
    soil_state:    ListState,
    plants:        Vec<Plant>,
    plant_state:   ListState,
    all_plants:    Vec<Plant>,
    upgradable:    HashSet<String>,
    grafts:        Vec<GraftStatus>,
    fences:        Vec<FenceInfo>,
    fence_state:   ListState,
    audit_lines:   Vec<String>,
    total_plants:  usize,
    focus:         Panel,
    db_exists:     bool,
    mode:          Mode,
    filter:        Filter,
    search_query:  String,
    search_results: Vec<Plant>,
    search_state:  ListState,
    seed_query:    String,
    seed_results:  Vec<SeedResult>,
    seed_state:    ListState,
    detail_plant:  Option<Plant>,
    message:       String,
    panel_rects:   [Rect; 5],
    needs_reload:  bool,
}

struct FenceInfo {
    name:   String,
    soil:   String,
    status: String,
    perms:  String,
}

struct SoilSummary {
    name:       String,
    kind:       String,
    trust:      String,
    count:      usize,
    explicit:   usize,
    upgradable: usize,
    disk_size:  String,
}

struct GraftStatus { plant: String, soil: String, host_path: String, alive: bool }
struct SeedResult  { name: String, version: Option<String>, description: Option<String>, soil: String }

#[derive(PartialEq, Clone, Copy)]
enum Panel { Soils, Plants, Fences, Grafts, Audit }
#[derive(PartialEq)]
enum Mode  { Normal, Search, Seed, Detail }
#[derive(PartialEq, Clone, Copy)]
enum Filter { All, Explicit, Deps, Upgradable }

impl Panel {
    fn next(self) -> Self { match self { Self::Soils=>Self::Plants, Self::Plants=>Self::Fences, Self::Fences=>Self::Grafts, Self::Grafts=>Self::Audit, Self::Audit=>Self::Soils } }
    fn prev(self) -> Self { match self { Self::Soils=>Self::Audit, Self::Plants=>Self::Soils, Self::Fences=>Self::Plants, Self::Grafts=>Self::Fences, Self::Audit=>Self::Grafts } }
}
impl Filter {
    fn next(self) -> Self { match self { Self::All=>Self::Explicit, Self::Explicit=>Self::Deps, Self::Deps=>Self::Upgradable, Self::Upgradable=>Self::All } }
    fn label(self) -> &'static str { match self { Self::All=>"all", Self::Explicit=>"explicit", Self::Deps=>"deps", Self::Upgradable=>"upgradable" } }
}

impl App {
    fn load() -> Result<Self, Box<dyn std::error::Error>> {
        let db_exists = db::db_path().exists();
        let cfg = config::load_config()?;
        let soil_defs = config::resolve_soils(&cfg)?;

        let mut all_plants: Vec<Plant> = Vec::new();
        let mut all_grafts: Vec<Graft> = Vec::new();
        let mut soils: Vec<SoilSummary> = Vec::new();
        let mut upgradable = HashSet::new();

        if db_exists {
            let conn = db::open()?;
            all_plants = db::list_plants(&conn, None)?;
            for def in &soil_defs {
                if let Ok(ps) = db::list_plants(&conn, Some(&def.name)) {
                    for p in &ps {
                        if let Ok(gs) = db::list_grafts_for(&conn, &p.name, &p.soil) {
                            all_grafts.extend(gs);
                        }
                    }
                }
            }
        }

        // Fetch upgradable + disk usage for all soils in parallel.
        let metas = crate::adapter::fetch_soil_metadata(&soil_defs);

        for def in &soil_defs {
            let meta = metas.iter().find(|m| m.name == def.name);
            let upg = meta.map(|m| &m.upgradable).cloned().unwrap_or_default();
            let sp: Vec<&Plant> = all_plants.iter().filter(|p| p.soil == def.name).collect();
            let upg_count = sp.iter().filter(|p| upg.contains(&p.name)).count();

            for name in &upg {
                upgradable.insert(format!("{}\t{}", name, def.name));
            }

            let disk = meta.map(|m| m.disk_size.clone()).unwrap_or_else(|| "—".into());

            soils.push(SoilSummary {
                name: def.name.clone(),
                kind: format!("{:?}", def.kind).to_lowercase(),
                trust: format!("{:?}", def.trust).to_lowercase(),
                count: sp.len(),
                explicit: sp.iter().filter(|p| p.explicit).count(),
                upgradable: upg_count,
                disk_size: disk,
            });
        }

        let grafts: Vec<GraftStatus> = all_grafts.iter().map(|g| GraftStatus {
            plant: g.plant.clone(), soil: g.soil.clone(),
            host_path: g.host_path.clone(),
            alive: std::path::Path::new(&g.host_path).exists(),
        }).collect();

        // Load fence manifests and check container status.
        let fence_engine = if fence::bin_exists("podman") { "podman" } else { "docker" };
        let fences: Vec<FenceInfo> = fence::list_manifests().into_iter().map(|m| {
            let run_name = format!("{}-run", fence::container_name(&m.name));
            let status = std::process::Command::new(fence_engine)
                .args(["inspect", "--format", "{{.State.Status}}", &run_name])
                .output().ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_else(|| "stopped".into());
            FenceInfo {
                name: m.name.clone(),
                soil: m.soil.clone(),
                status,
                perms: fence::format_permissions_short(&m.permissions),
            }
        }).collect();

        let total_plants = all_plants.len();
        let mut soil_state = ListState::default();
        if !soils.is_empty() { soil_state.select(Some(0)); }
        let mut fence_state = ListState::default();
        if !fences.is_empty() { fence_state.select(Some(0)); }

        let mut app = App {
            soil_defs, soils, soil_state,
            plants: Vec::new(), plant_state: ListState::default(),
            all_plants, upgradable, grafts, fences, fence_state,
            audit_lines: load_audit_tail(30),
            total_plants, focus: Panel::Soils, db_exists,
            mode: Mode::Normal, filter: Filter::All,
            search_query: String::new(), search_results: Vec::new(), search_state: ListState::default(),
            seed_query: String::new(), seed_results: Vec::new(), seed_state: ListState::default(),
            detail_plant: None,
            message: String::new(),
            panel_rects: [Rect::default(); 5],
            needs_reload: false,
        };
        app.refresh_plants();
        Ok(app)
    }

    fn selected_soil(&self) -> Option<&SoilSummary> { self.soil_state.selected().and_then(|i| self.soils.get(i)) }
    fn selected_soil_def(&self) -> Option<&SoilDef> {
        self.selected_soil().and_then(|s| self.soil_defs.iter().find(|d| d.name == s.name))
    }

    fn refresh_plants(&mut self) {
        let soil = match self.selected_soil() { Some(s) => s.name.clone(), None => return };
        let all: Vec<Plant> = self.all_plants.iter().filter(|p| p.soil == soil).cloned().collect();
        self.plants = match self.filter {
            Filter::All       => all,
            Filter::Explicit  => all.into_iter().filter(|p| p.explicit).collect(),
            Filter::Deps      => all.into_iter().filter(|p| !p.explicit).collect(),
            Filter::Upgradable => all.into_iter().filter(|p| self.is_upgradable(p)).collect(),
        };
        self.plant_state = ListState::default();
        if !self.plants.is_empty() { self.plant_state.select(Some(0)); }
    }

    fn is_upgradable(&self, p: &Plant) -> bool { self.upgradable.contains(&format!("{}\t{}", p.name, p.soil)) }

    fn scroll_soils(&mut self, d: i32) { sl(&mut self.soil_state, self.soils.len(), d); self.refresh_plants(); }
    fn scroll_plants(&mut self, d: i32) { sl(&mut self.plant_state, self.plants.len(), d); }
    fn scroll_fences(&mut self, d: i32) { sl(&mut self.fence_state, self.fences.len(), d); }
    fn scroll_search(&mut self, d: i32) { sl(&mut self.search_state, self.search_results.len(), d); }
    fn scroll_seed(&mut self, d: i32)   { sl(&mut self.seed_state, self.seed_results.len(), d); }

    fn do_search(&mut self) {
        let q = self.search_query.to_lowercase();
        if q.is_empty() { self.search_results.clear(); return; }
        self.search_results = self.all_plants.iter().filter(|p| p.name.to_lowercase().contains(&q)).cloned().collect();
        self.search_state = ListState::default();
        if !self.search_results.is_empty() { self.search_state.select(Some(0)); }
    }

    fn selected_plant(&self) -> Option<&Plant> {
        match self.mode {
            Mode::Search => self.search_state.selected().and_then(|i| self.search_results.get(i)),
            _            => self.plant_state.selected().and_then(|i| self.plants.get(i)),
        }
    }

    fn panel_at(&self, x: u16, y: u16) -> Option<Panel> {
        [Panel::Soils, Panel::Plants, Panel::Fences, Panel::Grafts, Panel::Audit].iter().enumerate()
            .find(|(i, _)| { let r = self.panel_rects[*i]; x >= r.x && x < r.x+r.width && y >= r.y && y < r.y+r.height })
            .map(|(_, &p)| p)
    }
}

fn sl(s: &mut ListState, n: usize, d: i32) {
    if n == 0 { return; }
    let i = s.selected().unwrap_or(0);
    s.select(Some(((i as i32 + d).rem_euclid(n as i32)) as usize));
}

// ── Terminal actions (drop out, run command, re-enter) ────────────────────────

fn run_petal_command(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    args: &[&str],
) -> Result<(), Box<dyn std::error::Error>> {
    // Leave alternate screen so user sees full terminal output.
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture)?;
    terminal.show_cursor()?;

    let exe = std::env::current_exe().unwrap_or_else(|_| "petal".into());
    let status = Command::new(&exe).args(args).status();

    println!("\n[press Enter to return to garden]");
    let _ = io::stdout().flush();
    let mut buf = String::new();
    let _ = io::stdin().read_line(&mut buf);

    // Re-enter alternate screen.
    enable_raw_mode()?;
    execute!(terminal.backend_mut(), EnterAlternateScreen, EnableMouseCapture)?;
    terminal.hide_cursor()?;
    terminal.clear()?;

    if let Err(e) = status { eprintln!("error: {e}"); }
    Ok(())
}

// ── Entry point ───────────────────────────────────────────────────────────────

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = App::load()?;
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    loop {
        if app.needs_reload {
            app = App::load()?;
        }
        terminal.draw(|f| render(f, &mut app))?;
        if !event::poll(Duration::from_millis(200))? { continue; }

        let quit = match event::read()? {
            Event::Key(key)    => handle_key(&mut app, &mut terminal, key)?,
            Event::Mouse(m)    => { handle_mouse(&mut app, m); false }
            _ => false,
        };
        if quit { break; }
    }

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen, DisableMouseCapture)?;
    terminal.show_cursor()?;
    Ok(())
}

// ── Key handling ──────────────────────────────────────────────────────────────

fn handle_key(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    key: crossterm::event::KeyEvent,
) -> Result<bool, Box<dyn std::error::Error>> {
    match app.mode {
        Mode::Detail => { if matches!(key.code, KeyCode::Esc|KeyCode::Enter|KeyCode::Char('q')) { app.detail_plant = None; app.mode = Mode::Normal; } }
        Mode::Search => match key.code {
            KeyCode::Esc       => { app.mode = Mode::Normal; app.message.clear(); }
            KeyCode::Enter     => { if let Some(p) = app.selected_plant().cloned() { app.detail_plant = Some(p); app.mode = Mode::Detail; } }
            KeyCode::Backspace => { app.search_query.pop(); app.do_search(); }
            KeyCode::Char(c)   => { app.search_query.push(c); app.do_search(); }
            KeyCode::Up        => app.scroll_search(-1),
            KeyCode::Down      => app.scroll_search(1),
            _ => {}
        },
        Mode::Seed => match key.code {
            KeyCode::Esc       => { app.mode = Mode::Normal; app.message.clear(); }
            KeyCode::Enter     => {
                // Install selected seed result.
                if let Some(r) = app.seed_state.selected().and_then(|i| app.seed_results.get(i)) {
                    let pkg = r.name.clone();
                    let soil = r.soil.clone();
                    app.mode = Mode::Normal;
                    run_petal_command(terminal, &["install", &pkg, "--soil", &soil, "--no-snapshot"])?;
                    app.needs_reload = true;
                }
            }
            KeyCode::Backspace => { app.seed_query.pop(); }
            KeyCode::Char(c)   => { app.seed_query.push(c); }
            KeyCode::Up        => app.scroll_seed(-1),
            KeyCode::Down      => app.scroll_seed(1),
            KeyCode::Tab       => {
                // Execute the seed search.
                if !app.seed_query.is_empty() {
                    app.message = "searching...".into();
                    app.seed_results.clear();
                    for def in &app.soil_defs {
                        let adapter = Adapter::new(def);
                        if let Ok(results) = adapter.search(&app.seed_query) {
                            for r in results {
                                if r.name.to_lowercase().contains(&app.seed_query.to_lowercase()) {
                                    app.seed_results.push(SeedResult {
                                        name: r.name, version: r.version,
                                        description: r.description, soil: def.name.clone(),
                                    });
                                }
                            }
                        }
                    }
                    app.seed_state = ListState::default();
                    if !app.seed_results.is_empty() { app.seed_state.select(Some(0)); }
                    app.message = format!("{} results", app.seed_results.len());
                }
            }
            _ => {}
        },
        Mode::Normal => match (key.code, key.modifiers) {
            (KeyCode::Char('q'), _) | (KeyCode::Char('c'), KeyModifiers::CONTROL) => return Ok(true),

            // Filters.
            (KeyCode::Char('f'), _) => { app.filter = app.filter.next(); app.refresh_plants(); }

            // Search installed.
            (KeyCode::Char('/'), _) => { app.mode = Mode::Search; app.search_query.clear(); app.search_results.clear(); app.message = "search installed".into(); }

            // Seed search (new packages).
            (KeyCode::Char('s'), _) => { app.mode = Mode::Seed; app.seed_query.clear(); app.seed_results.clear(); app.message = "type query, Tab to search, Enter to install".into(); }

            // Detail.
            (KeyCode::Enter, _) if app.focus == Panel::Plants => {
                if let Some(p) = app.selected_plant().cloned() { app.detail_plant = Some(p); app.mode = Mode::Detail; }
            }

            // Run fenced app.
            (KeyCode::Enter, _) if app.focus == Panel::Fences => {
                if let Some(fi) = app.fence_state.selected().and_then(|i| app.fences.get(i)) {
                    let name = fi.name.clone();
                    run_petal_command(terminal, &["fence", "run", &name])?;
                    app.needs_reload = true;
                }
            }

            // Remove selected plant or fence.
            (KeyCode::Char('x'), _) | (KeyCode::Delete, _) if app.focus == Panel::Plants => {
                if let Some(p) = app.selected_plant().cloned() {
                    run_petal_command(terminal, &["remove", &p.name, "--no-snapshot"])?;
                    app.needs_reload = true;
                }
            }
            (KeyCode::Char('x'), _) | (KeyCode::Delete, _) if app.focus == Panel::Fences => {
                if let Some(fi) = app.fence_state.selected().and_then(|i| app.fences.get(i)) {
                    let name = fi.name.clone();
                    run_petal_command(terminal, &["fence", "rm", &name])?;
                    app.needs_reload = true;
                }
            }

            // Fence install.
            (KeyCode::Char('F'), _) => {
                run_petal_command(terminal, &["fence", "install", "--help"])?;
                // After seeing help, user types the real command outside garden.
                // Or we could prompt — but dropping to terminal is simpler.
                app.needs_reload = true;
            }

            // Upgrade selected plant.
            (KeyCode::Char('u'), _) if app.focus == Panel::Plants => {
                if let Some(p) = app.selected_plant().cloned() {
                    run_petal_command(terminal, &["upgrade", &p.name, "--no-snapshot"])?;
                    app.needs_reload = true;
                }
            }
            (KeyCode::Char('u'), _) if app.focus == Panel::Fences => {
                if let Some(fi) = app.fence_state.selected().and_then(|i| app.fences.get(i)) {
                    let name = fi.name.clone();
                    run_petal_command(terminal, &["fence", "upgrade", &name])?;
                    app.needs_reload = true;
                }
            }

            // Upgrade all.
            (KeyCode::Char('U'), _) => {
                run_petal_command(terminal, &["upgrade", "--all", "--no-snapshot"])?;
                app.needs_reload = true;
            }

            // Refresh PM databases.
            (KeyCode::Char('R'), _) => {
                run_petal_command(terminal, &["refresh"])?;
                app.needs_reload = true;
            }

            // Sync.
            (KeyCode::Char('S'), _) => {
                run_petal_command(terminal, &["sync"])?;
                app.needs_reload = true;
            }

            // Navigation.
            (KeyCode::Tab, _)     => app.focus = app.focus.next(),
            (KeyCode::BackTab, _) => app.focus = app.focus.prev(),
            (KeyCode::Char('1'), _) => app.focus = Panel::Soils,
            (KeyCode::Char('2'), _) => app.focus = Panel::Plants,
            (KeyCode::Char('3'), _) => app.focus = Panel::Fences,
            (KeyCode::Char('4'), _) => app.focus = Panel::Grafts,
            (KeyCode::Char('5'), _) => app.focus = Panel::Audit,
            (KeyCode::Up   | KeyCode::Char('k'), _) => match app.focus { Panel::Soils=>app.scroll_soils(-1), Panel::Plants=>app.scroll_plants(-1), Panel::Fences=>app.scroll_fences(-1), _=>{} },
            (KeyCode::Down | KeyCode::Char('j'), _) => match app.focus { Panel::Soils=>app.scroll_soils(1),  Panel::Plants=>app.scroll_plants(1),  Panel::Fences=>app.scroll_fences(1),  _=>{} },
            (KeyCode::Left  | KeyCode::Char('h'), _) => app.focus = app.focus.prev(),
            (KeyCode::Right | KeyCode::Char('l'), _) => app.focus = app.focus.next(),
            _ => {}
        },
    }
    Ok(false)
}

fn handle_mouse(app: &mut App, m: MouseEvent) {
    if app.mode != Mode::Normal { return; }
    match m.kind {
        MouseEventKind::Down(MouseButton::Left) => { if let Some(p) = app.panel_at(m.column, m.row) { app.focus = p; } }
        MouseEventKind::ScrollUp   => match app.focus { Panel::Soils=>app.scroll_soils(-3), Panel::Plants=>app.scroll_plants(-3), Panel::Fences=>app.scroll_fences(-3), _=>{} },
        MouseEventKind::ScrollDown => match app.focus { Panel::Soils=>app.scroll_soils(3),  Panel::Plants=>app.scroll_plants(3),  Panel::Fences=>app.scroll_fences(3),  _=>{} },
        _ => {}
    }
}

// ── Rendering ─────────────────────────────────────────────────────────────────

fn render(f: &mut Frame, app: &mut App) {
    match app.mode {
        Mode::Detail => { render_detail(f, app); return; }
        Mode::Search => { render_search(f, app); return; }
        Mode::Seed   => { render_seed(f, app); return; }
        Mode::Normal => {}
    }

    let area = f.area();
    let outer = Layout::default().direction(Direction::Vertical)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(40), Constraint::Length(1)])
        .split(area);
    let top = Layout::default().direction(Direction::Horizontal)
        .constraints([Constraint::Length(42), Constraint::Min(0)])
        .split(outer[0]);
    let bottom = Layout::default().direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(33), Constraint::Percentage(34), Constraint::Percentage(33)])
        .split(outer[1]);

    app.panel_rects = [top[0], top[1], bottom[0], bottom[1], bottom[2]];
    render_soils(f, app, top[0]);
    render_plants(f, app, top[1]);
    render_fences(f, app, bottom[0]);
    render_grafts(f, app, bottom[1]);
    render_audit(f, app, bottom[2]);
    render_status(f, app, outer[2]);
}

fn bs(f: bool) -> Style { if f { Style::default().fg(Color::Green) } else { Style::default().fg(Color::DarkGray) } }

fn render_soils(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Panel::Soils;
    let items: Vec<ListItem> = app.soils.iter().map(|s| {
        let dot = if s.count > 0 { "●" } else { "○" };
        let upg = if s.upgradable > 0 { format!(" ↑{}", s.upgradable) } else { String::new() };
        let right = format!("{:>5} {:>7} {}{}", s.count, s.disk_size, s.kind, upg);
        let w = area.width.saturating_sub(6) as usize;
        let nw = w.saturating_sub(right.len() + 2);
        ListItem::new(Line::from(vec![
            Span::styled(format!("{dot} "), Style::default().fg(tc(&s.trust))),
            Span::raw(format!("{:<w$}", s.name, w = nw)),
            Span::styled(right, Style::default().fg(Color::DarkGray)),
        ]))
    }).collect();

    let total: usize = app.soils.iter().map(|s| s.count).sum();
    let total_upg: usize = app.soils.iter().map(|s| s.upgradable).sum();
    let title = if total_upg > 0 {
        format!(" soils — {} plants, {} upgradable ", total, total_upg)
    } else {
        format!(" soils — {} plants ", total)
    };
    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title).border_style(bs(focused)))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .highlight_symbol("▶ ");
    f.render_stateful_widget(list, area, &mut app.soil_state);
}

fn render_plants(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Panel::Plants;
    let sn = app.selected_soil().map(|s| s.name.as_str()).unwrap_or("—");
    let title = format!(" [{}] {} ({}) [f]ilter:{} ", sn, app.plants.len(),
        app.selected_soil().map(|s| s.explicit).unwrap_or(0),
        app.filter.label());

    let items: Vec<ListItem> = app.plants.iter().map(|p| {
        let upg = if app.is_upgradable(p) { "↑" } else { " " };
        let exp = if p.explicit { " " } else { "d" };
        let desc = p.description.as_deref().unwrap_or("");
        let dm = area.width.saturating_sub(46) as usize;
        let dt = if desc.len() > dm && dm > 1 { format!("{}…", &desc[..dm.saturating_sub(1)]) } else { desc.to_string() };
        let vc = if app.is_upgradable(p) { Color::Red } else { Color::Yellow };
        ListItem::new(Line::from(vec![
            Span::styled(upg, Style::default().fg(Color::Red)),
            Span::styled(exp, Style::default().fg(Color::DarkGray)),
            Span::styled(format!(" {:<22}", &p.name), Style::default().fg(Color::White)),
            Span::styled(format!("{:<14}", &p.version), Style::default().fg(vc)),
            Span::styled(dt, Style::default().fg(Color::DarkGray)),
        ]))
    }).collect();

    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title).border_style(bs(focused)))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .highlight_symbol("▶ ");
    f.render_stateful_widget(list, area, &mut app.plant_state);
}

fn render_fences(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Panel::Fences;
    let title = format!(" fences ({}) ", app.fences.len());
    let items: Vec<ListItem> = if app.fences.is_empty() {
        vec![ListItem::new(Span::styled("  no fenced apps", Style::default().fg(Color::DarkGray)))]
    } else {
        app.fences.iter().map(|fi| {
            let (dot, color) = match fi.status.as_str() {
                "running" => ("●", Color::Green),
                "exited" | "stopped" => ("○", Color::DarkGray),
                _ => ("○", Color::DarkGray),
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{dot} "), Style::default().fg(color)),
                Span::styled(format!("{:<16}", fi.name), Style::default().fg(Color::White)),
                Span::styled(format!("{:<10}", fi.soil), Style::default().fg(Color::DarkGray)),
                Span::styled(&fi.perms, Style::default().fg(Color::Yellow)),
            ]))
        }).collect()
    };
    let list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(title).border_style(bs(focused)))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .highlight_symbol("▶ ");
    f.render_stateful_widget(list, area, &mut app.fence_state);
}

fn render_grafts(f: &mut Frame, app: &App, area: Rect) {
    let alive = app.grafts.iter().filter(|g| g.alive).count();
    let broken = app.grafts.len() - alive;
    let title = format!(" grafts ({} active, {} broken) ", alive, broken);
    let items: Vec<ListItem> = if app.grafts.is_empty() {
        vec![ListItem::new(Span::styled("  no grafts", Style::default().fg(Color::DarkGray)))]
    } else {
        app.grafts.iter().map(|g| {
            let (i, c) = if g.alive { ("✓", Color::Green) } else { ("✗", Color::Red) };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {i} "), Style::default().fg(c)),
                Span::styled(format!("{:<18}", g.plant), Style::default().fg(Color::White)),
                Span::styled(format!("[{}] ", g.soil), Style::default().fg(Color::DarkGray)),
                Span::raw(&g.host_path),
            ]))
        }).collect()
    };
    f.render_widget(List::new(items).block(Block::default().borders(Borders::ALL).title(title).border_style(bs(app.focus==Panel::Grafts))), area);
}

fn render_audit(f: &mut Frame, app: &App, area: Rect) {
    let title = format!(" audit ({}) ", app.audit_lines.len());
    let text: Vec<Line> = if app.audit_lines.is_empty() {
        vec![Line::from(Span::styled("  no entries", Style::default().fg(Color::DarkGray)))]
    } else {
        app.audit_lines.iter().rev().map(|l| {
            let p: Vec<&str> = l.splitn(3, '\t').collect();
            if p.len() >= 3 { Line::from(vec![
                Span::styled(format!("{} ", p[0]), Style::default().fg(Color::DarkGray)),
                Span::styled(format!("{:<14}", p[1]), Style::default().fg(Color::Cyan)),
                Span::raw(p[2].replace('\t', " ")),
            ]) } else { Line::from(l.as_str()) }
        }).collect()
    };
    f.render_widget(Paragraph::new(text).block(Block::default().borders(Borders::ALL).title(title).border_style(bs(app.focus==Panel::Audit))).wrap(Wrap{trim:true}), area);
}

fn render_status(f: &mut Frame, app: &App, area: Rect) {
    let msg = if app.message.is_empty() { "" } else { &app.message };
    let text = Line::from(vec![
        Span::styled(format!(" {}", msg), Style::default().fg(Color::Yellow)),
        Span::styled("  [/]", Style::default().fg(Color::Green)), Span::styled("find ", Style::default().fg(Color::DarkGray)),
        Span::styled("[s]", Style::default().fg(Color::Green)), Span::styled("eed ", Style::default().fg(Color::DarkGray)),
        Span::styled("[f]", Style::default().fg(Color::Green)), Span::styled("ilter ", Style::default().fg(Color::DarkGray)),
        Span::styled("[u]", Style::default().fg(Color::Green)), Span::styled("pg ", Style::default().fg(Color::DarkGray)),
        Span::styled("[U]", Style::default().fg(Color::Green)), Span::styled("pgAll ", Style::default().fg(Color::DarkGray)),
        Span::styled("[x]", Style::default().fg(Color::Green)), Span::styled("rm ", Style::default().fg(Color::DarkGray)),
        Span::styled("[R]", Style::default().fg(Color::Green)), Span::styled("efr ", Style::default().fg(Color::DarkGray)),
        Span::styled("[S]", Style::default().fg(Color::Green)), Span::styled("ync ", Style::default().fg(Color::DarkGray)),
        Span::styled("[1-5]", Style::default().fg(Color::Green)), Span::styled("panel ", Style::default().fg(Color::DarkGray)),
        Span::styled("[q]", Style::default().fg(Color::Green)), Span::styled("uit", Style::default().fg(Color::DarkGray)),
    ]);
    f.render_widget(Paragraph::new(text), area);
}

// ── Overlays ──────────────────────────────────────────────────────────────────

fn render_search(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let ch = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(3), Constraint::Min(0), Constraint::Length(1)]).split(area);
    f.render_widget(Paragraph::new(Line::from(vec![
        Span::styled(" / ", Style::default().fg(Color::Green)), Span::raw(&app.search_query),
        Span::styled("_", Style::default().fg(Color::DarkGray)),
    ])).block(Block::default().borders(Borders::ALL).title(" search installed ").border_style(Style::default().fg(Color::Green))), ch[0]);

    let items: Vec<ListItem> = app.search_results.iter().map(|p| {
        let upg = if app.is_upgradable(p) { "↑" } else { " " };
        ListItem::new(Line::from(vec![
            Span::styled(upg, Style::default().fg(Color::Red)),
            Span::styled(format!("[{:<8}] ", p.soil), Style::default().fg(Color::DarkGray)),
            Span::styled(format!("{:<28}", p.name), Style::default().fg(Color::White)),
            Span::styled(&p.version, Style::default().fg(Color::Yellow)),
        ]))
    }).collect();
    f.render_stateful_widget(List::new(items).block(Block::default().borders(Borders::ALL).title(format!(" {} results ", app.search_results.len())).border_style(Style::default().fg(Color::Green)))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD)).highlight_symbol("▶ "), ch[1], &mut app.search_state);
    f.render_widget(Paragraph::new(Line::from(vec![
        Span::styled(" [Enter]", Style::default().fg(Color::Green)), Span::styled(" detail  ", Style::default().fg(Color::DarkGray)),
        Span::styled("[Esc]", Style::default().fg(Color::Green)), Span::styled(" back", Style::default().fg(Color::DarkGray)),
    ])), ch[2]);
}

fn render_seed(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let ch = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(3), Constraint::Min(0), Constraint::Length(1)]).split(area);
    f.render_widget(Paragraph::new(Line::from(vec![
        Span::styled(" seed: ", Style::default().fg(Color::Cyan)), Span::raw(&app.seed_query),
        Span::styled("_", Style::default().fg(Color::DarkGray)),
    ])).block(Block::default().borders(Borders::ALL).title(" search all soils ").border_style(Style::default().fg(Color::Cyan))), ch[0]);

    let items: Vec<ListItem> = app.seed_results.iter().map(|r| {
        let ver = r.version.as_deref().unwrap_or("");
        let desc = r.description.as_deref().unwrap_or("");
        let dm = ch[1].width.saturating_sub(55) as usize;
        let dt = if desc.len() > dm && dm > 1 { format!("{}…", &desc[..dm.saturating_sub(1)]) } else { desc.to_string() };
        ListItem::new(Line::from(vec![
            Span::styled(format!("[{:<8}] ", r.soil), Style::default().fg(Color::DarkGray)),
            Span::styled(format!("{:<28}", r.name), Style::default().fg(Color::White)),
            Span::styled(format!("{:<14}", ver), Style::default().fg(Color::Yellow)),
            Span::styled(dt, Style::default().fg(Color::DarkGray)),
        ]))
    }).collect();
    f.render_stateful_widget(List::new(items).block(Block::default().borders(Borders::ALL).title(format!(" {} results ", app.seed_results.len())).border_style(Style::default().fg(Color::Cyan)))
        .highlight_style(Style::default().bg(Color::DarkGray).add_modifier(Modifier::BOLD)).highlight_symbol("▶ "), ch[1], &mut app.seed_state);
    f.render_widget(Paragraph::new(Line::from(vec![
        Span::styled(" [Tab]", Style::default().fg(Color::Cyan)), Span::styled(" search  ", Style::default().fg(Color::DarkGray)),
        Span::styled("[Enter]", Style::default().fg(Color::Cyan)), Span::styled(" install  ", Style::default().fg(Color::DarkGray)),
        Span::styled("[Esc]", Style::default().fg(Color::Cyan)), Span::styled(" back", Style::default().fg(Color::DarkGray)),
    ])), ch[2]);
}

fn render_detail(f: &mut Frame, app: &App) {
    let area = f.area();
    let Some(plant) = &app.detail_plant else { return };
    let w = area.width.min(72); let h = area.height.min(22);
    let rect = Rect::new((area.width.saturating_sub(w))/2, (area.height.saturating_sub(h))/2, w, h);

    let upg = if app.is_upgradable(plant) { " (upgrade available)" } else { "" };
    let mut lines = vec![
        Line::from(vec![Span::styled(" Name:    ", Style::default().fg(Color::Cyan)), Span::styled(&plant.name, Style::default().fg(Color::White).add_modifier(Modifier::BOLD))]),
        Line::from(vec![Span::styled(" Version: ", Style::default().fg(Color::Cyan)), Span::styled(&plant.version, Style::default().fg(Color::Yellow)), Span::styled(upg, Style::default().fg(Color::Red))]),
        Line::from(vec![Span::styled(" Soil:    ", Style::default().fg(Color::Cyan)), Span::raw(&plant.soil)]),
        Line::from(vec![Span::styled(" Status:  ", Style::default().fg(Color::Cyan)), Span::raw(if plant.explicit {"explicit"} else {"dependency"})]),
    ];
    if let Some(ref d) = plant.description { lines.push(Line::from(vec![Span::styled(" Summary: ", Style::default().fg(Color::Cyan)), Span::raw(d.as_str())])); }

    let pg: Vec<&GraftStatus> = app.grafts.iter().filter(|g| g.plant == plant.name && g.soil == plant.soil).collect();
    if !pg.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(" Grafts:", Style::default().fg(Color::Cyan))));
        for g in &pg {
            let (i, c) = if g.alive {("✓", Color::Green)} else {("✗", Color::Red)};
            lines.push(Line::from(vec![Span::styled(format!("   {i} "), Style::default().fg(c)), Span::raw(&g.host_path)]));
        }
    }
    lines.push(Line::from("")); lines.push(Line::from(Span::styled(" [Enter/Esc] close", Style::default().fg(Color::DarkGray))));

    f.render_widget(ratatui::widgets::Clear, rect);
    f.render_widget(Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(format!(" {} ", plant.name)).border_style(Style::default().fg(Color::Cyan))).wrap(Wrap{trim:false}), rect);
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn tc(t: &str) -> Color { match t { "high"=>Color::Green, "medium"=>Color::Yellow, "low"=>Color::Red, _=>Color::Cyan } }

fn load_audit_tail(n: usize) -> Vec<String> {
    for path in [audit::user_log_path(), audit::system_log_path()] {
        if let Ok(c) = std::fs::read_to_string(&path) {
            let l: Vec<String> = c.lines().map(String::from).collect();
            return l[l.len().saturating_sub(n)..].to_vec();
        }
    }
    Vec::new()
}
