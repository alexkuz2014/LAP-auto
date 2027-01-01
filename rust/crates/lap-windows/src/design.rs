//! Compact portrait design system. All icons are drawn as local vectors in
//! egui; no icon fonts, bitmap assets, remote resources, or random emoji.
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

pub const BG: Color32 = Color32::from_rgb(21, 20, 24);
pub const PANEL: Color32 = Color32::from_rgb(28, 26, 32);
pub const CARD: Color32 = Color32::from_rgb(36, 33, 40);
pub const BORDER: Color32 = Color32::from_rgb(69, 61, 72);
pub const TEXT: Color32 = Color32::from_rgb(249, 242, 238);
pub const MUTED: Color32 = Color32::from_rgb(197, 184, 197);
pub const ACCENT: Color32 = Color32::from_rgb(255, 166, 147);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(70, 43, 48);
pub const VIOLET: Color32 = Color32::from_rgb(204, 176, 247);
pub const WARN: Color32 = Color32::from_rgb(247, 201, 133);
pub const ERROR: Color32 = Color32::from_rgb(255, 145, 153);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab { Overview, Device, Tools, Settings }
#[derive(Clone, Copy)]
pub enum Icon {
    Overview, Device, Planner, Settings, Bot, Shield, Refresh, Play, Stop, Download,
    Check, Eye, Close, Back, Home, Key, Link, Search, Copy, Arrow, Alert, Caravan, Covert, Harvest, Pursuit,
}

pub fn configure(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = PANEL;
    style.visuals.hyperlink_color = VIOLET;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
    style.visuals.extreme_bg_color = Color32::from_rgb(23, 21, 26);
    style.visuals.faint_bg_color = CARD;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.selection.bg_fill = ACCENT_DARK;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    style.visuals.widgets.inactive.bg_fill = CARD;
    style.visuals.widgets.inactive.weak_bg_fill = CARD;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(55, 48, 59);
    style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(55, 48, 59);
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
        Icon::Overview => { // Rising sun on the horizon.
            path(p,rect,&[[0.08,0.64],[0.92,0.64]],s);
            path(p,rect,&[[0.23,0.60],[0.26,0.43],[0.36,0.30],[0.50,0.26],[0.64,0.30],[0.74,0.43],[0.77,0.60]],s);
            path(p,rect,&[[0.28,0.82],[0.72,0.82]],s);
        }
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
        Icon::Caravan => { icon_rect(p,rect,0.12,0.23,0.58,0.47,s);path(p,rect,&[[0.70,0.40],[0.83,0.40],[0.92,0.55],[0.92,0.70],[0.70,0.70]],s);p.circle_stroke(at(0.30,0.77),radius(0.105),s);p.circle_stroke(at(0.77,0.77),radius(0.105),s); }
        Icon::Covert => { icon_rect(p,rect,0.11,0.27,0.78,0.61,s);path(p,rect,&[[0.33,0.27],[0.33,0.12],[0.67,0.12],[0.67,0.27]],s);path(p,rect,&[[0.12,0.48],[0.88,0.48]],s);icon_rect(p,rect,0.42,0.40,0.16,0.19,s); }
        Icon::Harvest => { path(p,rect,&[[0.51,0.91],[0.51,0.14]],s);path(p,rect,&[[0.51,0.51],[0.27,0.36],[0.12,0.16],[0.34,0.20],[0.51,0.40]],s);path(p,rect,&[[0.51,0.74],[0.75,0.58],[0.90,0.38],[0.68,0.42],[0.51,0.62]],s); }
        Icon::Pursuit => { p.circle_stroke(at(0.62,0.45),radius(0.26),s);path(p,rect,&[[0.62,0.30],[0.70,0.45],[0.62,0.60],[0.54,0.45],[0.62,0.30]],s);path(p,rect,&[[0.12,0.26],[0.32,0.26]],s);path(p,rect,&[[0.06,0.45],[0.27,0.45]],s);path(p,rect,&[[0.17,0.65],[0.34,0.65]],s); }
        Icon::Alert => {p.circle_stroke(at(0.5,0.5),radius(0.39),s);path(p,rect,&[[0.5,0.27],[0.5,0.54]],s);p.circle_filled(at(0.5,0.70),radius(0.045),color);}
    }
}

/// Local mark: a split horizon. The tray uses the same three-colour silhouette.
pub fn logo(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), Sense::hover());
    ui.painter().rect_filled(r, 9, BG);
    ui.painter().circle_filled(r.center() - egui::vec2(0.0, 2.0), 9.0, ACCENT);
    ui.painter().rect_filled(Rect::from_min_max(r.center() + egui::vec2(-10.0, 1.0), r.center() + egui::vec2(10.0, 9.0)), 0, BG);
    for (dx, dy) in [(11.0, 3.0), (7.0, 7.0)] {
        let c = r.center() + egui::vec2(0.0, dy);
        ui.painter().line_segment([c - egui::vec2(dx, 0.0), c + egui::vec2(dx, 0.0)], Stroke::new(1.6, VIOLET));
    }
}

/// Decorative scene has its own clipped canvas and never competes with form fields.
/// Everything here is vector geometry, independent of OS fonts and screen scale.
pub fn horizon(ui: &mut Ui) {
    let (r, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 108.0), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, "Рабочий стол"));
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
    let at = |x: f32, y: f32| egui::pos2(r.left() + x*r.width(), r.top() + y*r.height());
    let mut sky = egui::Mesh::default();
    for (pos, color) in [(r.left_top(), Color32::from_rgb(57,36,52)), (r.right_top(), Color32::from_rgb(65,47,83)),
                         (r.right_bottom(), Color32::from_rgb(132,78,101)), (r.left_bottom(), Color32::from_rgb(96,58,72))] {
        sky.colored_vertex(pos, color);
    }
    sky.add_triangle(0, 1, 2); sky.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(sky));
    // Original scan-lined sunset, oblique ridge, shoreline and guide marks.
    let sun = at(0.79,0.46);
    p.circle_filled(sun,23.0,ACCENT);
    for (y,width) in [(3.5,1.3),(9.0,2.0),(14.0,2.8),(19.0,3.8)] {
        let dx=(23.0_f32.powi(2)-y*y).sqrt();
        p.line_segment([sun+egui::vec2(-dx,y),sun+egui::vec2(dx,y)], Stroke::new(width,Color32::from_rgb(83,51,75)));
    }
    let distance = Color32::from_rgb(66,46,66);
    // Each ridge is a monotone strip of triangles, not a concave filled polygon.
    let ridge = [(0.0,0.77),(0.14,0.66),(0.27,0.73),(0.38,0.61),(0.51,0.72),(0.62,0.69),(0.81,0.82),(0.92,0.63),(1.0,0.70)];
    let mut ground = egui::Mesh::default();
    for (x,y) in ridge { ground.colored_vertex(at(x,y),distance); ground.colored_vertex(at(x,1.0),Color32::from_rgb(42,34,48)); }
    for i in 0..ridge.len() as u32-1 {let j=2*i;ground.add_triangle(j,j+1,j+2);ground.add_triangle(j+1,j+3,j+2);}
    p.add(egui::Shape::mesh(ground));
    for (start,end,y) in [(0.01,0.39,0.84),(0.27,0.52,0.9),(0.65,0.82,0.87),(0.09,0.25,0.96)] {
        p.line_segment([at(start,y),at(end,y)],Stroke::new(1.0,Color32::from_rgb(131,99,128)));
    }
    p.text(r.left_top()+egui::vec2(15.0,12.0),Align2::LEFT_TOP,"О Б З О Р   /   0 1",FontId::monospace(10.0),VIOLET);
    p.text(r.left_top()+egui::vec2(14.0,30.0),Align2::LEFT_TOP,"Рабочий стол",FontId::proportional(27.5),TEXT);
}

pub fn state_line(ui:&mut Ui, label:&str, value:&str, color:Color32) {
    ui.scope(|ui| {
      ui.spacing_mut().interact_size.y = 17.0;
      ui.horizontal(|ui|{
        ui.label(egui::RichText::new(label).size(13.0).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
            ui.label(egui::RichText::new(value).size(13.0).strong().color(color));
        });
      });
    });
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
            ui.spacing_mut().interact_size.y = 12.0;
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
    let width=ui.available_width().max(1.0);
    let galley=ui.painter().layout(label.to_owned(),FontId::proportional(13.5),Color32::WHITE,(width-48.0).max(1.0));
    let height=(galley.size().y+14.0).max(42.0);
    let (rect,response) = ui.allocate_exact_size(egui::vec2(width,height), if enabled {Sense::click()} else {Sense::hover()});
    response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Button,enabled,label));
    let (fill,ink)=if !enabled {(PANEL,Color32::from_rgb(154,142,154))}
        else if primary {(if response.hovered(){Color32::from_rgb(255,190,170)}else{ACCENT},BG)}
        else {(if response.hovered(){Color32::from_rgb(58,50,62)}else{PANEL},TEXT)};
    ui.painter().rect_filled(rect,9,fill);
    if response.has_focus() {ui.painter().rect_stroke(rect.expand(1.0),10,Stroke::new(2.0,VIOLET),egui::StrokeKind::Outside);}
    if !primary || !enabled { ui.painter().rect_stroke(rect,9,Stroke::new(1.0_f32,BORDER),egui::StrokeKind::Inside); }
    let ir=Rect::from_center_size(egui::pos2(rect.left()+23.0,rect.center().y),egui::vec2(19.0,19.0));
    paint_icon(ui.painter(),ir,icon,if primary {ink}else{if enabled{ACCENT}else{ink}});
    ui.painter().with_clip_rect(rect.shrink(2.0)).galley_with_override_text_color(egui::pos2(rect.left()+40.0,rect.center().y-galley.size().y*0.5),galley,ink);
    response
}
pub fn icon_button(ui:&mut Ui,icon:Icon,tip:&str,enabled:bool)->Response {
    let enabled=enabled&&ui.is_enabled();
    let (rect,response)=ui.allocate_exact_size(egui::vec2(42.0,38.0),if enabled{Sense::click()}else{Sense::hover()});
    ui.painter().rect_filled(rect,9,if enabled&&response.hovered(){CARD}else{PANEL});
    ui.painter().rect_stroke(rect,9,Stroke::new(1.0_f32,BORDER),egui::StrokeKind::Inside);
    paint_icon(ui.painter(),Rect::from_center_size(rect.center(),egui::vec2(20.0,20.0)),icon,if enabled{ACCENT}else{MUTED});
    response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Button,enabled,tip));
    if response.has_focus(){ui.painter().rect_stroke(rect,9,Stroke::new(2.0,VIOLET),egui::StrokeKind::Inside);}
    response.on_hover_text(tip)
}
pub fn tab_item(ui:&mut Ui,tab:Tab,selected:Tab,width:f32,enabled:bool)->Response {
    let (label,icon)=match tab {Tab::Overview=>("Главная",Icon::Overview),Tab::Device=>("Игра",Icon::Device),Tab::Tools=>("План",Icon::Planner),Tab::Settings=>("Настройки",Icon::Settings)};
    let (rect,response)=ui.allocate_exact_size(Vec2::new(width.max(60.0),53.0),if enabled{Sense::click()}else{Sense::hover()});
    let active=tab==selected;
    if enabled&&(active || response.hovered()) {ui.painter().rect_filled(rect,10,if active{ACCENT_DARK}else{CARD});}
    response.widget_info(||egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel,enabled,active,label));
    if response.has_focus(){ui.painter().rect_stroke(rect,10,Stroke::new(2.0,VIOLET),egui::StrokeKind::Inside);}
    let color=if !enabled{Color32::from_rgb(112,105,117)}else if active{ACCENT}else{MUTED};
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
/// an externally sourced asset. Transparent rounded corners and a split horizon.
pub fn app_icon()->egui::IconData {
    let mut rgba=Vec::with_capacity(64*64*4);
    for y in 0i32..64 { for x in 0i32..64 {
        let dx=if x<12{12-x}else if x>51{x-51}else{0};
        let dy=if y<12{12-y}else if y>51{y-51}else{0};
        let alpha=if dx*dx+dy*dy<=144 {255} else {0};
        let disc=(x-32)*(x-32)+(y-28)*(y-28)<=17*17 && y<=33;
        let wake=((11..53).contains(&x)&&(36..39).contains(&y))
            || ((19..45).contains(&x)&&(44..47).contains(&y));
        let color=if disc{ACCENT}else if wake{VIOLET}else{BG};
        rgba.extend_from_slice(&[color.r(),color.g(),color.b(),alpha]);
    }}
    egui::IconData{rgba,width:64,height:64}
}

/// Compact two-column navigation. The label is laid out within the tile rather
/// than determining its width; no horizontal scroll at phone-sized widths.
pub fn choice_tile(ui:&mut Ui,label:&str,icon:Icon,active:bool,width:f32)->Response {
    let (r,response)=ui.allocate_exact_size(egui::vec2(width.max(64.),52.),Sense::click());
    response.widget_info(||egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel,true,active,label));
    let fill=if active{ACCENT_DARK}else if response.hovered(){CARD}else{PANEL};
    let stroke=if active{ACCENT}else if response.hovered(){VIOLET}else{BORDER};
    let ink=if active{ACCENT}else{TEXT};
    ui.painter().rect_filled(r,10,fill);
    ui.painter().rect_stroke(r,10,Stroke::new(1.0,stroke),egui::StrokeKind::Inside);
    if response.has_focus(){ui.painter().rect_stroke(r.shrink(2.),8,Stroke::new(2.,VIOLET),egui::StrokeKind::Inside);}
    let icon_rect=Rect::from_center_size(egui::pos2(r.left()+18.,r.center().y),egui::vec2(21.,21.));
    paint_icon(ui.painter(),icon_rect,icon,if active{ACCENT}else{VIOLET});
    let g=ui.painter().layout(label.to_owned(),FontId::proportional(13.),ink,(r.width()-41.).max(12.));
    ui.painter().with_clip_rect(r.shrink(3.)).galley(egui::pos2(r.left()+35.,r.center().y-g.size().y*0.5),g,ink);
    response
}
/// A bounded readable result. No command output is rendered as a live status.
pub fn notice(ui:&mut Ui,title:&str,text:&str,color:Color32){
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.,BORDER)).corner_radius(10)
        .inner_margin(egui::Margin::same(10)).show(ui,|ui|{
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(title).size(12.).strong().color(color));
            ui.label(egui::RichText::new(text).size(13.).color(TEXT));
        });
}

#[cfg(test)]
mod access_tests {
    use super::*;
    #[test]
    fn main_action_is_keyboard_activated_and_disabled_action_is_not(){
        let ctx=egui::Context::default();configure(&ctx);
        for enabled in [true,false]{
            let mut fired=false;
            let input=|events|egui::RawInput{screen_rect:Some(Rect::from_min_size(Pos2::ZERO,egui::vec2(360.,720.))),events,..Default::default()};
            let _=ctx.run(input(vec![]),|ctx|{egui::CentralPanel::default().show(ctx,|ui|{let r=action(ui,"Настроить Android",Icon::Download,true,enabled);r.request_focus();});});
            let _=ctx.run(input(vec![egui::Event::Key{key:egui::Key::Enter,physical_key:None,pressed:true,repeat:false,modifiers:egui::Modifiers::NONE}]),|ctx|{egui::CentralPanel::default().show(ctx,|ui|{fired=action(ui,"Настроить Android",Icon::Download,true,enabled).clicked();});});
            assert_eq!(fired,enabled);
            let _=ctx.run(input(vec![egui::Event::Key{key:egui::Key::Enter,physical_key:None,pressed:false,repeat:false,modifiers:egui::Modifiers::NONE}]),|_|{});
        }
    }
}
