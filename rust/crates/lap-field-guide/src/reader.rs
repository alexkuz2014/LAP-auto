//! Bounded, explicitly initiated local screenshot analysis. Raw OCR is transient.
use crate::{Finding, Focus, Frame, Word};
use image::{imageops::{resize,FilterType},RgbaImage};
use lap_screen_text as o;
use std::path::{Path,PathBuf};
pub use lap_screen_text::{Language,TesseractProvider};
pub fn provider(exe:PathBuf,data:PathBuf,language:Language)->Result<TesseractProvider,&'static str>{
    TesseractProvider::new(exe,data,language).map_err(|_|"Локальный OCR или выбранный язык не найден. Проверьте комплект OCR и язык игры.")
}
pub fn read(width:u32,height:u32,pixels:&[u8],provider:&TesseractProvider)->Result<Option<Finding>,&'static str>{
    read_while(width,height,pixels,provider,||true)
}
pub fn read_while(width:u32,height:u32,pixels:&[u8],provider:&TesseractProvider,allowed:impl Fn()->bool)->Result<Option<Finding>,&'static str>{
    read_focused_while(width,height,pixels,provider,Focus::Any,allowed)
}
pub fn read_focused_while(width:u32,height:u32,pixels:&[u8],provider:&TesseractProvider,focus:Focus,allowed:impl Fn()->bool)->Result<Option<Finding>,&'static str>{
    let started=std::time::Instant::now();
    let active=||allowed()&&started.elapsed()<std::time::Duration::from_secs(30);
    if !active(){return Err("Разбор отменён.");}

    let band=u64::from(width)*u64::from(height);
    if width<120||height<120||width>4096||height>4096||band>8*1024*1024||band*4!=pixels.len() as u64{
        return Err("Размер кадра не поддерживается.")
    }
    if pixels.chunks_exact(4).any(|p|p[3]!=255){return Err("Прозрачный кадр не поддерживается.")}
    let Some(img)=RgbaImage::from_raw(width,height,pixels.to_vec()) else{return Err("Повреждённый кадр.")};
    // Effective 1x and enlarged up to 2x; never feed more than the OCR pixel budget.
    // Tile-free downsampling preserves screen geometry. Results are mapped back
    // to the original pixels used for independent colour/shape checks.
    let fit=(o::MAX_CROP_PIXELS as f64/band as f64).sqrt().min(1.0);
    let mut seen:Option<Finding>=None;
    let mut target:Option<Finding>=None;
    let mut conflict=false;
    let mut readings=ConsistentReadings::default();
    let mut tutorial_consensus=TutorialConsensus::default();
    let mut expedition_consensus=ExpeditionConsensus::default();
    let mut receipt=None;
    // At most once, even when the general reader uses several scales or OCR modes.
    let tutorial_mode=matches!(focus,Focus::Any|Focus::Tutorial);
    let additional=if tutorial_mode {crate::tutorial::supplement(&Frame{width,height,rgba:pixels,words:&[]},provider,&active)} else {Vec::new()};

    let mut passes=vec![(fit,true,false),((o::MAX_CROP_PIXELS as f64/band as f64).sqrt().min(2.0),false,false),
        ((o::MAX_CROP_PIXELS as f64/band as f64).sqrt().min(2.0),true,true)];
    // Native-size dense OCR preserves the original type on the production card;
    // enlargement can otherwise lose the positive hourly-rate digits.
    if matches!(focus,Focus::Herb|Focus::Any){passes.push((fit,false,false));}
    // Keep unmodified RGB alongside green-channel OCR: tiny map digits and
    // node stocks may only survive this enlarged sparse pass. Still bounded.
    if focus==Focus::Expedition{passes.push(((o::MAX_CROP_PIXELS as f64/band as f64).sqrt().min(2.0),true,false));}
    let mut processed=Vec::new();
    for (scale,sparse,green) in passes {
        if !active(){return Err("Локальная сессия закрыта или время анализа истекло.");}
        let w=(width as f64*scale).floor().max(1.0) as u32;
        let h=(height as f64*scale).floor().max(1.0) as u32;
        let key=(w,h,sparse,green);
        if processed.contains(&key){continue;}
        processed.push(key);
        let mut sample=if w==width&&h==height { img.clone() } else {let filter=if focus==Focus::Expedition && sparse && !green && w>width{FilterType::Lanczos3}else{FilterType::Triangle};resize(&img,w,h,filter)};
        if green { for p in sample.pixels_mut(){let v=p[1];p.0=[v,v,v,255];} }
        let src=o::Frame::new(1,w,h,o::PixelFormat::Rgba8,sample.as_raw()).map_err(|_|"Недопустимый кадр OCR.")?;
        let region=o::Rect{x:0,y:0,width:w,height:h};
        let r=(if sparse{o::recognize_sparse}else{o::recognize})(&src,region,Some(provider),o::Approval::ReadOneCrop)
            .map_err(|_|"OCR не завершил чтение кадра. Проверьте язык и файлы из комплекта.")?;
        let mut words=r.lines.into_iter().flat_map(|l|l.words).map(|p|{
            let x=(u64::from(p.bounds.x)*u64::from(width)/u64::from(w))as u32;
            let y=(u64::from(p.bounds.y)*u64::from(height)/u64::from(h))as u32;
            let right=(u64::from(p.bounds.x+p.bounds.width)*u64::from(width)).div_ceil(u64::from(w))as u32;
            let bottom=(u64::from(p.bounds.y+p.bounds.height)*u64::from(height)).div_ceil(u64::from(h))as u32;
            Word{text:p.text,x,y,w:right-x,h:bottom-y,confidence:p.confidence}
        }).collect::<Vec<_>>();
        let f=Frame{width,height,rgba:pixels,words:&words};
        if !active(){return Err("Локальная сессия закрыта или время анализа истекло.");}
        if green && focus!=Focus::Tutorial {
            if let Some(extra)=crate::city::prerequisite_words(&f,provider){words.extend(extra);}
        }else if !green && focus!=Focus::Tutorial{
            let mut extra=crate::survivors::supplement(&f,provider);
            if matches!(focus,Focus::Expedition|Focus::Any){extra.extend(crate::caravan::supplement(&f,provider));}
            crate::survivors::merge_supplement(&mut words,extra);
        }
        if !active(){return Err("Локальная сессия закрыта или время анализа истекло.");}
        if !additional.is_empty(){crate::survivors::merge_supplement(&mut words,additional.clone());}
        let f=Frame{width,height,rgba:pixels,words:&words};
        let candidate=crate::inspect_focused(&f,focus);
        if tutorial_mode {
            let tutorial=if focus==Focus::Tutorial {candidate}else{crate::tutorial::inspect(&f)};
            tutorial_consensus.observe(tutorial, candidate);
            tutorial_consensus.blocker(crate::tutorial::blocking_overlay(&f));
        }
        if focus==Focus::Expedition {expedition_consensus.observe(candidate);}
        if let Some(result)=candidate {
            readings.observe(result);
            // The after-state has precedence over a partially visible underlying
            // panel. Don't lose an explicit receipt behind a weaker earlier pass.
            if matches!(result.scene,"Выжившие распределены"|"Награды тайной операции"|"Город: несколько видов продукции"){if !tutorial_mode{return Ok(Some(result));} receipt.get_or_insert(result);}
            if let Some(t)=result.target{
                if let Some(prev)=target{
                    if prev.scene!=result.scene || prev.target.is_some_and(|p|p.label!=t.label ||
                        p.x.abs_diff(t.x)>width/50+3 || p.y.abs_diff(t.y)>height/50+3){conflict=true;}
                }else{target=Some(result);}
            }
            if seen.is_none(){seen=Some(Finding{target:None,..result});}
        }
    }
    Ok(if tutorial_consensus.conflict || expedition_consensus.conflict{None}else if receipt.is_some(){receipt}else if conflict{None}else{target.or(seen).map(|mut f|{ f.measurement=readings.for_scene(f.scene); f })})
}
// OCR modes run independently. A missing reading is not another scene; two
// different suggested expedition panels from the *same pixels* are ambiguous.
#[derive(Default)]
struct ExpeditionConsensus { first: Option<&'static str>, conflict: bool }
impl ExpeditionConsensus {
    fn observe(&mut self, hit: Option<Finding>) {
        if let Some(f) = hit {
            if self.first.is_some_and(|s| s != f.scene) { self.conflict = true; }
            self.first = Some(f.scene);
        }
    }
}
#[cfg(test)]
mod expedition_consensus_test {
    use super::*;
    #[test]
    fn contradictory_modes_do_not_select_the_first_rally_scene() {
        let f = |scene| Some(Finding { scene, detail:"", measurement:None, target:None });
        let mut c = ExpeditionConsensus::default();
        for hit in [f("card"),None,f("card")] { c.observe(hit); }
        assert!(!c.conflict);
        for hit in [f("mail"),f("card"),None] { c.observe(hit); assert!(c.conflict); }
    }
}
// A known tutorial frame makes conflicting typed OCR passes indeterminate.
#[derive(Default)]
struct TutorialConsensus { first:Option<crate::tutorial::Stage>, unrelated:bool, blocked:bool, conflict:bool }
impl TutorialConsensus {
    fn blocker(&mut self, found:bool){self.blocked|=found;self.conflict|=self.first.is_some() && self.blocked;}
    fn observe(&mut self, tutorial:Option<Finding>, candidate:Option<Finding>) {
        if let Some(stage)=tutorial.as_ref().and_then(crate::tutorial::stage_of) {
            // None from generic inspect on a positive tutorial means a same-pass collision.
            if self.first.is_some_and(|s|s!=stage)||candidate.as_ref().and_then(crate::tutorial::stage_of)!=Some(stage){self.conflict=true;}
            self.first=Some(stage);
        }
        self.unrelated|=candidate.is_some_and(|f|crate::tutorial::stage_of(&f).is_none());
        self.conflict|=self.first.is_some() && (self.unrelated||self.blocked);
    }
}
// Two consistent layout/scale passes are required even for a typed local number.
// A disagreeing high-confidence pass suppresses it, rather than choosing a favourite.
#[derive(Default)]
struct ConsistentReadings { first:Option<(&'static str,crate::Measurement)>, count:u8, conflict:bool }
impl ConsistentReadings {
    fn observe(&mut self, f:Finding) {
        let Some(m)=f.measurement else{return};
        if let Some(first)=self.first { if first!=(f.scene,m){self.conflict=true;} }
        else {self.first=Some((f.scene,m));}
        self.count=self.count.saturating_add(1);
    }
    fn for_scene(&self, scene:&str)->Option<crate::Measurement> {
        self.first.filter(|(s,_)|*s==scene&&self.count>=2&&!self.conflict).map(|(_,m)|m)
    }
}
pub fn read_png(path:&Path,p:&TesseractProvider)->Result<Option<Finding>,&'static str>{
    read_png_focused(path,p,Focus::Any)
}
pub fn read_png_focused(path:&Path,p:&TesseractProvider,focus:Focus)->Result<Option<Finding>,&'static str>{
    read_png_sized_focused(path,p,focus).map(|(_,res)|res)
}
/// Read two selected images independently; no device adapter or external effect.
pub fn compare_pngs(before:&Path,after:&Path,p:&TesseractProvider)->Result<crate::replay::ReplayReport,&'static str>{
    compare_pngs_focused(before,after,p,Focus::Any)
}
pub fn compare_pngs_focused(before:&Path,after:&Path,p:&TesseractProvider,focus:Focus)->Result<crate::replay::ReplayReport,&'static str>{
    let (a_size,a)=read_png_sized_focused(before,p,focus)?;
    let (b_size,b)=read_png_sized_focused(after,p,focus)?;
    Ok(crate::replay::compare(a.as_slice(),b.as_slice(),a_size,b_size))
}
pub fn read_png_sized(path:&Path,p:&TesseractProvider)->Result<((u32,u32),Option<Finding>),&'static str>{
    read_png_sized_focused(path,p,Focus::Any)
}
/// Decode and inspect the same bounded file descriptor; dimensions and finding belong to one frame.
pub fn read_png_sized_focused(path:&Path,p:&TesseractProvider,focus:Focus)->Result<((u32,u32),Option<Finding>),&'static str>{
    use std::io::{Read,Cursor};
    #[cfg(not(unix))] use std::fs::File;
    #[cfg(windows)]
    let owned=if path.is_absolute(){path.to_owned()}else{
        std::env::current_dir().map_err(|_|"Недоступна текущая папка.")?.join(path)
    };
    #[cfg(windows)]
    let path=crate::portable::local_input(owned).ok_or("Нужен обычный PNG на локальном диске Windows (не сетевой путь).")?;
    #[cfg(windows)]
    let path=path.as_path();
    #[cfg(windows)]
    if !o::fixed_local_file(path){return Err("Нужен обычный PNG на локальном диске Windows, не ссылка или сетевой путь.");}
    if !path.symlink_metadata().is_ok_and(|m|m.is_file()&&m.len()<=10*1024*1024){return Err("Нужен обычный локальный PNG до 10 МиБ.")}
    #[cfg(unix)] let fd={
        use std::{fs::OpenOptions,os::unix::fs::OpenOptionsExt};
        OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK|libc::O_NOFOLLOW).open(path)
    };
    #[cfg(not(unix))] let fd=File::open(path);
    let fd=fd.map_err(|_|"Не удалось открыть выбранный PNG.")?;
    if !fd.metadata().is_ok_and(|m|m.is_file()&&m.len()<=10*1024*1024){return Err("Нужен обычный PNG до 10 МиБ.")}
    let mut bytes=Vec::new();fd.take(10*1024*1024+1).read_to_end(&mut bytes).map_err(|_|"Не удалось прочитать PNG.")?;
    if bytes.len()>10*1024*1024||bytes.len()<24||!bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"){return Err("Ожидается PNG.")}
    let w=u32::from_be_bytes(bytes[16..20].try_into().unwrap());let h=u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    if w<120||h<120||w>4096||h>4096||u64::from(w)*u64::from(h)>8*1024*1024{return Err("Размер PNG вне лимита.")}
    let mut decoder=image::ImageReader::with_format(Cursor::new(&bytes),image::ImageFormat::Png);
    let mut limits=image::Limits::default();limits.max_image_width=Some(4096);limits.max_image_height=Some(4096);limits.max_alloc=Some(80*1024*1024);decoder.limits(limits);
    let img=decoder.decode().map_err(|_|"Не удалось декодировать PNG.")?.to_rgba8();
    read_focused_while(w,h,img.as_raw(),p,focus,||true).map(|finding|((w,h),finding))
}
/// System executable is chosen from a fixed location, never PATH. Windows
/// accepts only the verified packaged distribution and fails closed if moved.
pub fn default_provider(lang:Language)->Result<TesseractProvider,&'static str>{
    #[cfg(windows)]
    let (exe,data)=crate::portable::checked_paths().ok_or("Распакуйте весь Windows-архив: папка ocr отсутствует или не прошла проверку.")?;
    #[cfg(not(windows))]
    let (exe,data)=(PathBuf::from("/usr/bin/tesseract"),PathBuf::from("/usr/share/tesseract-ocr/5/tessdata"));
    provider(exe,data,lang)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_measurement_requires_consensus_and_matching_scene(){
        let make=|n|Finding{scene:"Rate",detail:"",target:None,measurement:Some(crate::Measurement::HerbHourly(n))};
        let mut r=ConsistentReadings::default();
        r.observe(make(120));assert_eq!(r.for_scene("Rate"),None);
        r.observe(make(120));assert_eq!(r.for_scene("Rate"),Some(crate::Measurement::HerbHourly(120)));
        assert_eq!(r.for_scene("Unrelated"),None);
        r.observe(make(128));assert_eq!(r.for_scene("Rate"),None);
    }
    #[test]
    fn actual_sized_input_validation_keeps_files_offline() {
        let out=std::env::temp_dir().join(format!("lap-no-file-{}",std::process::id()));
        // Default paths never accept filename/PATH overrides from a command.
        assert!(provider(out.clone(),out,Language::English).is_err());
    }
}

/// Invoked by release readback on the shipped exe + guarded static OCR models.
pub fn packaged_smoke()->bool {
    // Two original, locale-specific word cards. Neither is a game screen.
    // Success requires exact text from the correct model AND no game finding.
    [(Language::English, include_bytes!("../fixtures/ocr-latin.png").as_slice(), "HARVEST"),
     (Language::Russian, include_bytes!("../fixtures/ocr-cyrillic.png").as_slice(), "УРОЖАЙ")]
        .into_iter().all(|(lang,bytes,expected)|{
            let Ok(p)=default_provider(lang)else{return false;};
            let Ok(img)=image::load_from_memory_with_format(bytes,image::ImageFormat::Png)else{return false;};
            let img=img.to_rgba8();let (w,h)=img.dimensions();
            let Ok(f)=o::Frame::new(1,w,h,o::PixelFormat::Rgba8,img.as_raw())else{return false;};
            let exact=o::recognize(&f,o::Rect{x:0,y:0,width:w,height:h},Some(&p),o::Approval::ReadOneCrop)
                .is_ok_and(|r|r.lines.into_iter().flat_map(|l|l.words).map(|w|w.text).collect::<String>()==expected);
            exact&&read(w,h,img.as_raw(),&p).is_ok_and(|r|r.is_none())
        })
}

#[cfg(test)]
mod tutorial_agreement_tests {
    use super::*;
    use crate::tutorial::Stage;
    fn finding(s: Stage)->Finding {Finding{scene:s.label_ru(),detail:s.guidance_ru(),target:None,measurement:None}}
    #[test]fn preserves_agreement_and_abstains_on_contradictory_types(){
        let medicine=Some(finding(Stage::MedicineObjective));
        let waiting=Some(finding(Stage::MedicineWait));
        let unrelated=Some(Finding{scene:"Другая сцена",detail:"",target:Some(crate::Target{x:4,y:3,label:"Тест"}),measurement:None});
        let mut equal=TutorialConsensus::default();
        for pair in [(medicine,medicine),(None,None),(medicine,medicine)]{equal.observe(pair.0,pair.1);}
        assert!(!equal.conflict);
        equal.blocker(true); assert!(equal.conflict);
        let mut blocked=TutorialConsensus::default();blocked.blocker(true);blocked.observe(medicine,medicine);assert!(blocked.conflict);
        for pair in [[(medicine,medicine),(waiting,waiting)],[(medicine,medicine),(None,unrelated)],[(None,unrelated),(medicine,medicine)],[(medicine,None),(medicine,medicine)]]{
            let mut s=TutorialConsensus::default();for item in pair{s.observe(item.0,item.1);}assert!(s.conflict);
        }
    }
}
