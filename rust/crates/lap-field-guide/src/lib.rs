//! Built-in LAP screen recognizers. Observations never contain arbitrary OCR text;
//! no input, taps, credentials or network permissions in this crate.
#![forbid(unsafe_code)]
mod city;
mod daily;
mod resources;
mod survivors;
mod world;
pub mod reader;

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
pub struct Finding {pub scene:&'static str,pub detail:&'static str,pub target:Option<Target>}
#[derive(Clone, Copy, PartialEq, Eq,Debug)]
pub struct Target {pub x:u32,pub y:u32,pub label:&'static str}
/// Keep city-HUD evidence as a fallback; never choose between conflicting
/// non-city scenarios or two alternative clickable targets.
pub fn inspect(f:&Frame<'_>)->Option<Finding>{
    if !f.valid(){return None;}
    let mut found=[daily::inspect(f),world::inspect(f),survivors::inspect(f),resources::inspect(f)].into_iter().flatten();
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
