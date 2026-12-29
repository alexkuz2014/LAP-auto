//! Compact portrait design system. All icons are drawn as local vectors in
//! egui; no icon fonts, bitmap assets, remote resources, or random emoji.
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

pub const BG: Color32 = Color32::from_rgb(10, 15, 23);
pub const PANEL: Color32 = Color32::from_rgb(16, 24, 35);
pub const CARD: Color32 = Color32::from_rgb(20, 31, 44);
pub const BORDER: Color32 = Color32::from_rgb(39, 56, 73);
pub const TEXT: Color32 = Color32::from_rgb(234, 241, 247);
pub const MUTED: Color32 = Color32::from_rgb(154, 174, 193);
pub const ACCENT: Color32 = Color32::from_rgb(112, 232, 179);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(20, 66, 53);
pub const WARN: Color32 = Color32::from_rgb(247, 194, 112);
pub const ERROR: Color32 = Color32::from_rgb(247, 136, 142);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab { Overview, Device, Tools, Settings }
#[derive(Clone, Copy)]
pub enum Icon {
    Overview, Device, Planner, Settings, Bot, Shield, Refresh, Play, Stop, Download,
    Check, Eye, Close, Back, Home, Key, Link, Search, Copy, Arrow, Alert,
}

pub fn configure(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = PANEL;
    style.visuals.extreme_bg_color = Color32::from_rgb(12, 19, 28);
    style.visuals.faint_bg_color = CARD;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.selection.bg_fill = ACCENT_DARK;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.widgets.inactive.bg_fill = CARD;
    style.visuals.widgets.inactive.weak_bg_fill = CARD;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(30, 45, 59);
    style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(30, 45, 59);
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.widgets.active.bg_fill = ACCENT_DARK;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    style.spacing.item_spacing = egui::vec2(8.0, 9.0);
    style.spacing.button_padding = egui::vec2(10.0, 7.0);
    style.spacing.interact_size = egui::vec2(38.0, 34.0);
    style.spacing.text_edit_width = 250.0;
    style.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(24.0));
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(14.0));
    style.text_styles.insert(egui::TextStyle::Small, FontId::proportional(11.5));
    style.text_styles.insert(egui::TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace));
    ctx.set_style(style);
}

fn path(p: &egui::Painter, rect: Rect, points: &[[f32; 2]], stroke: Stroke) {
    let at = |v: [f32; 2]| -> Pos2 { egui::pos2(rect.left() + v[0] * rect.width(), rect.top() + v[1] * rect.height()) };
    for pair in points.windows(2) { p.line_segment([at(pair[0]), at(pair[1])], stroke); }
}
fn icon_rect(p:&egui::Painter, rect:Rect, x:f32,y:f32,w:f32,h:f32, s:Stroke) {
    path(p,rect,&[[x,y],[x+w,y],[x+w,y+h],[x,y+h],[x,y]],s);
}
pub fn paint_icon(p: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = Stroke::new((rect.width()*0.075).clamp(1.35,2.1), color);
    let at = |x:f32,y:f32| egui::pos2(rect.left()+rect.width()*x,rect.top()+rect.height()*y);
    let radius = |v:f32| rect.width()*v;
    match icon {
        Icon::Overview => { for x in [0.17,0.56] { for y in [0.17,0.56] {icon_rect(p,rect,x,y,0.27,0.27,s);} } }
        Icon::Planner => { icon_rect(p,rect,0.18,0.16,0.64,0.72,s);path(p,rect,&[[0.33,0.08],[0.33,0.26]],s);path(p,rect,&[[0.67,0.08],[0.67,0.26]],s);path(p,rect,&[[0.30,0.47],[0.40,0.57],[0.57,0.39]],s);path(p,rect,&[[0.62,0.47],[0.72,0.47]],s);path(p,rect,&[[0.30,0.70],[0.70,0.70]],s); }
        Icon::Device => { icon_rect(p,rect,0.26,0.08,0.48,0.84,s); path(p,rect,&[[0.40,0.18],[0.60,0.18]],s); path(p,rect,&[[0.42,0.81],[0.58,0.81]],s); }
        Icon::Settings => { for (y,x) in [(0.23,0.36),(0.50,0.68),(0.77,0.42)] { path(p,rect,&[[0.13,y],[0.87,y]],s);p.circle_filled(at(x,y),radius(0.10),color); } }
        Icon::Bot => { path(p,rect,&[[0.11,0.44],[0.89,0.12],[0.73,0.86],[0.50,0.65],[0.36,0.78],[0.38,0.54],[0.11,0.44]],s);path(p,rect,&[[0.38,0.54],[0.73,0.27],[0.50,0.65]],s); }
        Icon::Shield => { path(p,rect,&[[0.5,0.08],[0.83,0.22],[0.81,0.57],[0.67,0.78],[0.5,0.90],[0.33,0.78],[0.19,0.57],[0.17,0.22],[0.5,0.08]],s);path(p,rect,&[[0.34,0.48],[0.45,0.59],[0.67,0.36]],s); }
        Icon::Refresh => { path(p,rect,&[[0.82,0.33],[0.72,0.18],[0.55,0.13],[0.36,0.17],[0.21,0.30],[0.15,0.50],[0.22,0.72],[0.40,0.84],[0.59,0.85],[0.76,0.74],[0.84,0.56]],s);path(p,rect,&[[0.64,0.34],[0.82,0.34],[0.82,0.15]],s); }
        Icon::Play => { path(p,rect,&[[0.31,0.16],[0.82,0.50],[0.31,0.84],[0.31,0.16]],s); }
        Icon::Stop => { icon_rect(p,rect,0.23,0.23,0.54,0.54,s); }
        Icon::Download => { path(p,rect,&[[0.5,0.12],[0.5,0.64]],s);path(p,rect,&[[0.25,0.42],[0.5,0.68],[0.75,0.42]],s);path(p,rect,&[[0.16,0.71],[0.16,0.87],[0.84,0.87],[0.84,0.71]],s); }
        Icon::Check => path(p,rect,&[[0.18,0.52],[0.39,0.73],[0.83,0.27]],s),
        Icon::Eye => { path(p,rect,&[[0.08,0.5],[0.24,0.31],[0.5,0.22],[0.76,0.31],[0.92,0.5],[0.76,0.69],[0.5,0.78],[0.24,0.69],[0.08,0.5]],s);p.circle_stroke(at(0.5,0.5),radius(0.16),s); }
        Icon::Close => {path(p,rect,&[[0.22,0.22],[0.78,0.78]],s);path(p,rect,&[[0.78,0.22],[0.22,0.78]],s);}
        Icon::Back => {path(p,rect,&[[0.45,0.20],[0.16,0.50],[0.45,0.80]],s);path(p,rect,&[[0.17,0.50],[0.86,0.50]],s);}
        Icon::Home => {path(p,rect,&[[0.11,0.46],[0.5,0.12],[0.89,0.46]],s);path(p,rect,&[[0.23,0.42],[0.23,0.84],[0.77,0.84],[0.77,0.42]],s);}
        Icon::Key => {p.circle_stroke(at(0.31,0.35),radius(0.20),s);path(p,rect,&[[0.44,0.50],[0.83,0.88],[0.87,0.75],[0.74,0.62]],s);}
        Icon::Link => {path(p,rect,&[[0.41,0.26],[0.57,0.10],[0.74,0.09],[0.90,0.25],[0.89,0.41],[0.73,0.57]],s);path(p,rect,&[[0.59,0.74],[0.43,0.90],[0.26,0.91],[0.10,0.75],[0.11,0.59],[0.27,0.43]],s);path(p,rect,&[[0.35,0.65],[0.65,0.35]],s);}
        Icon::Search => {p.circle_stroke(at(0.42,0.42),radius(0.26),s);path(p,rect,&[[0.62,0.62],[0.85,0.85]],s);}
        Icon::Copy => {icon_rect(p,rect,0.32,0.28,0.54,0.58,s);path(p,rect,&[[0.18,0.68],[0.18,0.12],[0.70,0.12],[0.70,0.20]],s);}
        Icon::Arrow => {path(p,rect,&[[0.20,0.50],[0.82,0.50]],s);path(p,rect,&[[0.55,0.22],[0.82,0.50],[0.55,0.78]],s);}
        Icon::Alert => {p.circle_stroke(at(0.5,0.5),radius(0.39),s);path(p,rect,&[[0.5,0.27],[0.5,0.54]],s);p.circle_filled(at(0.5,0.70),radius(0.045),color);}
    }
}

pub fn logo(ui:&mut Ui) {
    let (rect,_) = ui.allocate_exact_size(egui::vec2(42.0,42.0),Sense::hover());
    ui.painter().rect_filled(rect,11,ACCENT);
    paint_icon(ui.painter(),rect.shrink(8.0),Icon::Device,BG);
}
pub fn muted(ui:&mut Ui, text:impl Into<String>) {
    ui.label(egui::RichText::new(text).size(12.0).color(MUTED));
}
pub fn section(ui:&mut Ui, title:&str, subtitle:&str) {
    ui.label(egui::RichText::new(title).size(24.0).strong().color(TEXT));
    if !subtitle.is_empty() { muted(ui,subtitle); }
}
pub fn card<R>(ui:&mut Ui, add:impl FnOnce(&mut Ui)->R)->R {
    egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0_f32,BORDER)).corner_radius(13)
        .inner_margin(egui::Margin::same(13)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        }).inner
}
pub fn title(ui:&mut Ui, icon:Icon, title:&str) {
    ui.horizontal(|ui| {
        let (r,_) = ui.allocate_exact_size(egui::vec2(22.0,22.0),Sense::hover());
        paint_icon(ui.painter(),r,icon,ACCENT);
        ui.label(egui::RichText::new(title).size(16.0).strong().color(TEXT));
    });
}
pub fn badge(ui:&mut Ui, text:&str, color:Color32) {
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32,BORDER)).corner_radius(9)
        .inner_margin(egui::Margin::symmetric(8,5)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x=5.0;
                let (r,_) = ui.allocate_exact_size(egui::vec2(7.0,7.0),Sense::hover());
                ui.painter().circle_filled(r.center(),3.0,color);
                ui.label(egui::RichText::new(text).size(11.0).color(TEXT));
            });
        });
}

/// Full-width action with explicit enabled/disabled styling and vector glyph.
pub fn action(ui:&mut Ui,label:&str,icon:Icon,primary:bool,enabled:bool)->Response {
    let enabled=enabled&&ui.is_enabled();
    let (rect,response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(80.0),42.0), if enabled {Sense::click()} else {Sense::hover()});
    let (fill,ink)=if !enabled {(PANEL,Color32::from_rgb(104,123,141))}
        else if primary {(if response.hovered(){Color32::from_rgb(145,246,201)}else{ACCENT},BG)}
        else {(if response.hovered(){Color32::from_rgb(35,51,65)}else{PANEL},TEXT)};
    ui.painter().rect_filled(rect,9,fill);
    if !primary || !enabled { ui.painter().rect_stroke(rect,9,Stroke::new(1.0_f32,BORDER),egui::StrokeKind::Inside); }
    let ir=Rect::from_center_size(egui::pos2(rect.left()+23.0,rect.center().y),egui::vec2(19.0,19.0));
    paint_icon(ui.painter(),ir,icon,if primary {ink}else{if enabled{ACCENT}else{ink}});
    ui.painter().with_clip_rect(rect.shrink(2.0)).text(egui::pos2(rect.left()+40.0,rect.center().y),Align2::LEFT_CENTER,label,FontId::proportional(13.5),ink);
    response
}
pub fn icon_button(ui:&mut Ui,icon:Icon,tip:&str,enabled:bool)->Response {
    let enabled=enabled&&ui.is_enabled();
    let (rect,response)=ui.allocate_exact_size(egui::vec2(42.0,38.0),if enabled{Sense::click()}else{Sense::hover()});
    ui.painter().rect_filled(rect,9,if enabled&&response.hovered(){CARD}else{PANEL});
    ui.painter().rect_stroke(rect,9,Stroke::new(1.0_f32,BORDER),egui::StrokeKind::Inside);
    paint_icon(ui.painter(),Rect::from_center_size(rect.center(),egui::vec2(20.0,20.0)),icon,if enabled{ACCENT}else{MUTED});
    response.on_hover_text(tip)
}
pub fn tab_item(ui:&mut Ui,tab:Tab,selected:Tab,width:f32)->Response {
    let (label,icon)=match tab {Tab::Overview=>("Обзор",Icon::Overview),Tab::Device=>("Экран",Icon::Device),Tab::Tools=>("План",Icon::Planner),Tab::Settings=>("Настройки",Icon::Settings)};
    let (rect,response)=ui.allocate_exact_size(Vec2::new(width.max(60.0),53.0),Sense::click());
    let active=tab==selected;
    if active || response.hovered() {ui.painter().rect_filled(rect,10,if active{ACCENT_DARK}else{CARD});}
    let color=if active{ACCENT}else{MUTED};
    let ir=Rect::from_center_size(egui::pos2(rect.center().x,rect.top()+16.0),egui::vec2(21.0,21.0));
    paint_icon(ui.painter(),ir,icon,color);
    ui.painter().text(egui::pos2(rect.center().x,rect.bottom()-10.0),Align2::CENTER_CENTER,label,FontId::proportional(11.5),color);
    response
}
pub fn placeholder(ui:&mut Ui, icon:Icon, heading:&str, detail:&str) {
    ui.vertical_centered(|ui| {
        ui.add_space(14.0);
        let (r,_) = ui.allocate_exact_size(egui::vec2(62.0,62.0),Sense::hover());
        ui.painter().rect_filled(r,16,ACCENT_DARK);
        paint_icon(ui.painter(),r.shrink(15.0),icon,ACCENT);
        ui.add_space(4.0);
        ui.label(egui::RichText::new(heading).size(16.0).strong());
        muted(ui,detail);
        ui.add_space(10.0);
    });
}

/// Matching local raster window icon; generated from a geometric mark, never
/// an externally sourced asset. Transparent rounded corners, dark phone line.
pub fn app_icon()->egui::IconData {
    let mut rgba=Vec::with_capacity(64*64*4);
    for y in 0i32..64 { for x in 0i32..64 {
        let dx=if x<12{12-x}else if x>51{x-51}else{0};
        let dy=if y<12{12-y}else if y>51{y-51}else{0};
        let alpha=if dx*dx+dy*dy<=144 {255} else {0};
        let phone=(20..44).contains(&x)&&(11..53).contains(&y)
            && (x<23||x>=41||y<14||y>=50);
        let details=(28..36).contains(&x)&&((17..19).contains(&y)||(45..47).contains(&y));
        let color=if phone||details{BG}else{ACCENT};
        rgba.extend_from_slice(&[color.r(),color.g(),color.b(),alpha]);
    }}
    egui::IconData{rgba,width:64,height:64}
}
