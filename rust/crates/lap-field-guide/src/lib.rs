//! Built-in LAP screen recognizers. Observations never contain arbitrary OCR text;
//! no input, taps, credentials or network permissions in this crate.
#![forbid(unsafe_code)]
mod city;
mod daily;
mod resources;
mod survivors;
mod world;
pub mod reader;
pub mod city_stock_sim;
mod city_grain;
mod city_other;
mod herb_hud;
mod materials;
mod season_ore;
pub mod gathering_plan;
pub mod world_command;
pub mod expeditions;
pub mod tutorial;
pub mod caravan;
pub mod covert_raid;
pub mod gold_thieves;
pub mod auto_gather;

#[derive(Clone)]
pub struct Word {
    pub text:String, pub x:u32, pub y:u32, pub w:u32, pub h:u32,
    /// Real OCR engine confidence in the closed interval 0..=100.
    pub confidence:f32,
}
pub struct Frame<'a> {
    pub width:u32,pub height:u32,pub rgba:&'a [u8],pub words:&'a [Word],
}
impl Frame<'_> {
    pub fn pixel(&self,x:u32,y:u32)->Option<[u8;3]> {
        if x>=self.width||y>=self.height{return None;}
        let i=(u64::from(y)*u64::from(self.width)+u64::from(x)).checked_mul(4)?;
        let i=usize::try_from(i).ok()?;
        let pixel=self.rgba.get(i..i.checked_add(4)?)?;
        (pixel[3]==255).then_some([pixel[0],pixel[1],pixel[2]])
    }
    fn valid(&self)->bool {
        (120..=4096).contains(&self.width)&&(120..=4096).contains(&self.height)
            && u64::from(self.width)*u64::from(self.height)<=8*1024*1024
            && u64::from(self.width)*u64::from(self.height)*4==self.rgba.len() as u64
            && self.words.len()<=1024
            && self.words.iter().all(|w| !w.text.is_empty()&&w.text.len()<=128
                && w.w>0 && w.h>0 && w.x.checked_add(w.w).is_some_and(|x|x<=self.width)
                && w.y.checked_add(w.h).is_some_and(|y|y<=self.height)
                && (0.0..=100.0).contains(&w.confidence))
    }
}
#[derive(Clone, Copy, PartialEq, Eq,Debug)]
pub struct Finding {pub measurement:Option<Measurement>,pub scene:&'static str,pub detail:&'static str,pub target:Option<Target>}
/// Closed typed measurements for local display; never raw OCR, never credited to an account.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Measurement {
    CovertMapKingdom(u32),
    HerbHourly(u64),
    HerbHud(herb_hud::CompactAmount),
}
impl Measurement {
    pub fn display(self)->String { match self {
        Self::CovertMapKingdom(n)=>format!("Номер карты: #{n}. Сервер владельца операции не подтверждён."),
        Self::HerbHourly(n)=>format!("Выработка по карточке: {n} травы/ч."),
        Self::HerbHud(n)=>format!("Запас на панели (округлён): {}.", n.display()),
    }}
}
#[derive(Clone, Copy, PartialEq, Eq,Debug)]
pub struct Target {pub x:u32,pub y:u32,pub label:&'static str}
/// A user-selected resource is compared only to its own evidence. This avoids
/// mistaking a potion flask on the same street for the neighbour's wood or grain.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Default)]
pub enum Focus { #[default] Any, Grain, Timber, Herb, Antitoxin, Cloth, Gearstone, IronOre, Expedition, Tutorial }
impl Focus {
    pub const ALL:[Self;10]=[Self::Any,Self::Tutorial,Self::Grain,Self::Timber,Self::Herb,Self::Antitoxin,Self::Cloth,Self::Gearstone,Self::IronOre,Self::Expedition];
    pub fn from_id(id:&str)->Option<Self>{Some(match id {
        "any"=>Self::Any,"tutorial"=>Self::Tutorial,"grain"=>Self::Grain,"timber"=>Self::Timber,"herb"=>Self::Herb,"antitoxin"=>Self::Antitoxin,"cloth"=>Self::Cloth,"gearstone"=>Self::Gearstone,"iron"=>Self::IronOre,"expedition"=>Self::Expedition,_=>return None,
    })}
    pub fn label(self)->&'static str{match self{Self::Any=>"Любой сценарий",Self::Tutorial=>"Обучение",Self::Grain=>"Зерно",Self::Timber=>"Древесина",Self::Herb=>"Травы",Self::Antitoxin=>"Противоядие",Self::Cloth=>"Ткань",Self::Gearstone=>"Камни снаряжения",Self::IronOre=>"Железная руда (сезон)",Self::Expedition=>"Экспедиции и рейды"}}
}
fn expedition_scene(f:&Frame<'_>)->Option<Finding>{
    let mut hits=[caravan::inspect(f),covert_raid::inspect(f),gold_thieves::inspect(f),auto_gather::inspect(f)].into_iter().flatten();
    let first=hits.next();if hits.next().is_some(){None}else{first}
}
pub fn inspect_focused(f:&Frame<'_>,focus:Focus)->Option<Finding>{
    if !f.valid(){return None;}
    match focus{Focus::Any=>inspect(f),Focus::Tutorial=>tutorial::inspect(f),Focus::Grain=>city_grain::inspect(f),Focus::Timber=>resources::inspect(f),Focus::Herb=>city_other::inspect_herb(f).or_else(||herb_hud::inspect(f)),Focus::Antitoxin=>city_other::inspect_antitoxin(f),Focus::Cloth=>materials::cloth(f),Focus::Gearstone=>materials::gearstone(f),Focus::IronOre=>season_ore::inspect(f),Focus::Expedition=>expedition_scene(f)}
        .filter(|r|r.target.is_none_or(|t|t.x<f.width&&t.y<f.height))
}
/// Keep city-HUD evidence as a fallback; never choose between conflicting
/// non-city scenarios or two alternative clickable targets.
pub fn inspect(f:&Frame<'_>)->Option<Finding>{
    if !f.valid(){return None;}
    let mut production=[resources::inspect(f),city_grain::inspect(f),city_other::inspect_herb(f),city_other::inspect_antitoxin(f)].into_iter().flatten();
    let first=production.next();
    let city_stock=if production.next().is_some(){Some(Finding {measurement:None,scene:"Город: несколько видов продукции",detail:"Выберите нужный ресурс, чтобы разобрать его отдельно. Ничего не нажато.",target:None})}else{first};
    let mut found=[tutorial::inspect(f),expedition_scene(f),materials::cloth(f),daily::inspect(f),world::inspect(f),survivors::inspect(f),season_ore::inspect(f),city_stock].into_iter().flatten();
    let a=found.next();
    if found.next().is_some(){return None;}
    let c=city::inspect(f);
    if a.is_some() && c.is_some_and(|r|r.target.is_some()) {return None;}
    a.or(c).filter(|r| r.target.is_none_or(|t|t.x<f.width&&t.y<f.height))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rejects_bad_inputs_and_bounds(){
        let f=Frame{width:u32::MAX,height:u32::MAX,rgba:&[],words:&[]};
        assert_eq!(inspect(&f),None);assert_eq!(f.pixel(u32::MAX-1,u32::MAX-1),None);
        let b=vec![255;160*320*4];
        let f=Frame{width:160,height:320,rgba:&b,words:&[]};
        assert_eq!(f.pixel(0,0),Some([255;3]));assert_eq!(f.pixel(160,1),None);assert_eq!(inspect(&f),None);
    }
}

#[cfg(windows)]
mod portable;
pub mod telegram;
pub mod replay;
pub mod daily_sim;
