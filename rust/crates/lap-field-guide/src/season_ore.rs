//! Read-only recognition of the English Frozen Era iron-mine production view.
//! No standalone resource icon, output number or per-pixel position authorizes input.
use crate::{Finding, Frame, Word};

const SCENE: &str = "Ледниковая эпоха: железная руда в мастерских";
const DETAIL: &str =
    "На кадре видны подписанные железные мастерские и метки накопленной руды. Нажатий не было; получение руды не подтверждено.";

fn clean(s: &str) -> &str {
    s.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '#')
}
fn is(w: &Word, s: &str) -> bool {
    w.confidence >= 45.0 && clean(&w.text).eq_ignore_ascii_case(s)
}
fn mid(w: &Word) -> (i32, i32) {
    ((w.x + w.w / 2) as i32, (w.y + w.h / 2) as i32)
}

struct Caption {
    x: i32,
    y: i32,
    span: i32,
    numbered: bool,
}

fn positive_number(w: &Word) -> bool {
    matches!(clean(&w.text), "#1" | "#2" | "#3" | "#4" | "#5") && w.confidence >= 55.0
}
fn has_numbered_workshop(f: &Frame<'_>, x: i32, y: i32, span: i32) -> bool {
    let aligned = |w: &Word| {
        let (cx, cy) = mid(w);
        cy > y && cy - y <= span * 2 / 3 && (cx - x).abs() <= span
    };
    f.words.iter().filter(|w| aligned(w) && is(w, "Workshop")).any(|w| {
        let (wx, wy) = mid(w);
        f.words.iter().any(|n| {
            let (nx, ny) = mid(n);
            positive_number(n) && aligned(n) && nx > wx
                && nx - wx <= span && (ny - wy).abs() <= (w.h as i32 / 2).max(4)
        })
    })
}

fn is_green([r, g, b]: [u8; 3]) -> bool {
    i16::from(g) > i16::from(r) + 16 && i16::from(g) > i16::from(b) + 12 && g >= 70
}
fn is_steel([r, g, b]: [u8; 3]) -> bool {
    let (r, g, b) = (i16::from(r), i16::from(g), i16::from(b));
    r >= 24 && b > r + 4 && b - r <= 65 && (g - r).abs() <= 38 && (r+g+b)/3 < 178
}
fn is_light([r, g, b]: [u8; 3]) -> bool { r.min(g).min(b) >= 181 && r.max(g).max(b)-r.min(g).min(b) <= 42 }
fn shape(f: &Frame<'_>, x: i32, y: i32, r: i32) -> bool {
    let px = |u: i32, v: i32| {
        let (xx, yy) = (x + (u * r) / 100, y + (v * r) / 100);
        if xx < 0 || yy < 0 { None } else { f.pixel(xx as u32, yy as u32) }
    };
    // Two separated green portions border the cool grey ingot, with light ink
    // along the lower edge. The icon cannot establish a scene without OCR.
    let count = |pts: &[(i32,i32)], pred: fn([u8;3])->bool| {
        pts.iter().filter(|&&(u,v)| px(u,v).is_some_and(pred)).count()
    };
    const NW: &[(i32,i32)] = &[(-75,-40),(-57,-57),(-44,-57),(-75,-24),(-38,-67),(-70,-50)];
    const SE: &[(i32,i32)] = &[(51,41),(62,34),(68,41),(74,24),(36,52),(50,56),(80,13)];
    const METAL: &[(i32,i32)] = &[(-45,0),(-11,1),(29,-12),(51,-27),(22,18),(-32,20),(6,3)];
    if count(NW,is_green)<3 || count(SE,is_green)<3 || count(METAL,is_steel)<5 {return false;}
    let ink = (-6..=6).flat_map(|u|(4..=9).map(move |v| (u*9,v*9)))
        .filter(|&(u,v)|px(u,v).is_some_and(is_light)).count();
    ink >= 4
}
fn has_marker(f: &Frame<'_>, a: &Caption) -> bool {
    // Measured *relative to each caption*, never relative to the frame corner.
    // The width cap in inspect bounds this search even on oversized OCR.
    for percent in [34, 39, 44, 49] {
        let r = a.span * percent / 100;
        let step = (r/7).max(2) as usize;
        let y0 = (a.y - 3*a.span).max(r);
        let y1 = a.y - 5*a.span/4;
        for y in (y0..=y1).step_by(step) {
            for x in (a.x-a.span/4..=a.x+a.span/4).step_by(step) {
                if shape(f,x,y,r) {return true;}
            }
        }
    }
    false
}

pub fn inspect(f: &Frame<'_>) -> Option<Finding> {
    if !f.valid() || f.width < 230 || f.height < 230 {return None;}
    const BLOCK: &[&str] = &["purchase","buy","upgrade","instant","refill","shop","checkout",
        "shortage","insufficient","pack","confirm","payment","offer","price"];
    if f.words.iter().any(|w| BLOCK.iter().any(|s| is(w,s))) {return None;}
    let iron: Vec<_> = f.words.iter().filter(|w| is(w,"Iron")).take(13).collect();
    let mine: Vec<_> = f.words.iter().filter(|w| is(w,"Mine")).take(13).collect();
    if !(2..=12).contains(&iron.len()) || !(2..=12).contains(&mine.len()) {return None;}
    let mut matched = Vec::new();
    for a in iron {
        let (_,ay)=mid(a);
        for b in &mine {
            let (_,by)=mid(b);
            let gap = i64::from(b.x) - i64::from(a.x+a.w);
            if !( -2..=i64::from(a.h.min(32)) ).contains(&gap)
                || (ay-by).abs() > (a.h.min(b.h) as i32/3).max(2) {continue;}
            let span = (b.x+b.w-a.x) as i32;
            if !(24..=170).contains(&span) {continue;}
            let (x,y) = (a.x as i32 + span/2,(ay+by)/2);
            if matched.iter().any(|p:&Caption|(p.x-x).abs()<span && (p.y-y).abs()<span) {continue;}
            let cap = Caption{x,y,span,numbered:has_numbered_workshop(f,x,y,span)};
            if has_marker(f,&cap) {matched.push(cap);break;}
        }
    }
    (matched.len() >= 2 && matched.iter().any(|p|p.numbered))
        .then_some(Finding {measurement:None,scene:SCENE,detail:DETAIL,target:None})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn word(s:&str,x:u32,y:u32,w:u32)->Word{
        Word{text:s.into(),x,y,w,h:14,confidence:90.}
    }
    fn words()->Vec<Word>{
        vec![word("Iron",127,230,30),word("Mine",163,230,34),word("Workshop",118,252,72),
             word("#3",191,252,19),word("Iron",305,390,30),word("Mine",341,390,34)]
    }
    // Original abstract geometry, not an extracted game image.
    fn canvas()->Vec<u8>{
        let mut b=vec![58;480*520*4];
        for p in b.chunks_exact_mut(4){p[3]=255;}
        for (x,y) in [(162i32,67i32),(340,226)]{
            for dy in -28i32..=28{for dx in -28i32..=28{
                if dx*dx+dy*dy>28*28{continue;}
                let color = if dy > 12 && dx%7==0 {[232,237,239]}
                    else if dy.abs()<8 || (dx-dy).abs()<14 && dx*dx+dy*dy<17*17 {[75,83,100]}
                    else {[57,148,60]};
                let k=(((y+dy)*480+x+dx)*4)as usize;
                b[k..k+3].copy_from_slice(&color);
            }}
        }
        b
    }
    #[test] fn two_marked_mines_with_numbered_caption_are_observation_only(){
        let b=canvas();let ws=words();let f=Frame{width:480,height:520,rgba:&b,words:&ws};
        let r=inspect(&f).expect("two distinct mine captions and bounded markers");
        assert_eq!(r.scene,SCENE);assert!(r.target.is_none());
    }
    #[test] fn reject_isolated_ore_caption_only_shops_and_unlabelled_mines(){
        let b=canvas();let words=words();
        let run=|ws:&[Word],p:&[u8]|inspect(&Frame{width:480,height:520,rgba:p,words:ws});
        assert!(run(&words, &vec![255u8;b.len()]).is_none());
        assert!(run(&words[..4],&b).is_none());
        let mut none=words.clone(); none[3].confidence=10.;assert!(run(&none,&b).is_none());
        let mut modal=words.clone();modal.push(word("Instant",62,55,60));assert!(run(&modal,&b).is_none());
        let mut no=words;no[4].text="Diamond".into();assert!(run(&no,&b).is_none());
    }
}
