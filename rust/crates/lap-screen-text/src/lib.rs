//! One-shot local screenshot text analysis. Never captures a screen, launches
//! Android, sends input, contacts a service, or stores/logs images or text.
//! Untrusted/unknown text, geometry or provider errors are never action evidence.
use std::{fmt, fs, path::{Component, Path, PathBuf}, process::{Command, Stdio}, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const MAX_FRAME_SIDE: u32 = 4096;
pub const MAX_FRAME_PIXELS: u64 = 8 * 1024 * 1024;
pub const MAX_CROP_PIXELS: u64 = 2 * 1024 * 1024;
const MAX_PNG_BYTES: usize = 7 * 1024 * 1024;
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_ROWS: usize = 4096;
const MAX_LINES: usize = 128;
const MAX_WORDS: usize = 1024;
const MAX_WORD_BYTES: usize = 128;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_MODEL_BYTES: u64 = 128 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat { Rgb8, Rgba8 }
impl PixelFormat {
    fn channels(self) -> usize { match self { Self::Rgb8=>3, Self::Rgba8=>4 } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval { Denied, ReadOneCrop }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language { English, Russian }
impl Language {
    fn code(self)->&'static str { match self { Self::English=>"eng", Self::Russian=>"rus" } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadState { Text, NoText }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OcrError {
    ConsentRequired, Unavailable, InvalidFrame, InvalidCrop, TransparentCrop,
    InvalidProvider, InvalidLanguageData, ImageEncoding, WorkerContext,
    ProviderStart, ProviderFailed, TimedOut, OutputLimit, InvalidOutput,
}
impl fmt::Display for OcrError {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
        f.write_str(match self {
            Self::ConsentRequired=>"OCR requires approval for this crop.",
            Self::Unavailable=>"No local OCR provider is selected.",
            Self::InvalidFrame=>"Unsupported image dimensions or pixel byte count.",
            Self::InvalidCrop=>"OCR crop is empty, outside the frame, or exceeds its size limit.",
            Self::TransparentCrop=>"OCR requires visible opaque pixels in the selected crop.",
            Self::InvalidProvider=>"Select an existing, trusted local Tesseract executable and data directory.",
            Self::InvalidLanguageData=>"The selected local OCR language data is missing or unsafe.",
            Self::ImageEncoding=>"Could not encode the selected crop in memory.",
            Self::WorkerContext=>"Run OCR on a dedicated local worker thread.",
            Self::ProviderStart=>"Could not start the selected local OCR provider.",
            Self::ProviderFailed=>"The local OCR provider did not complete successfully.",
            Self::TimedOut=>"The local OCR provider exceeded its time limit.",
            Self::OutputLimit=>"The local OCR result exceeded its size limit.",
            Self::InvalidOutput=>"The local OCR provider returned invalid result geometry or text.",
        })
    }
}
impl std::error::Error for OcrError {}

/// Caller-supplied frame identity is returned unchanged. It is not a trusted
/// device/session identity, proof of freshness, or permission to act.
pub struct Frame<'a> {
    id:u64, width:u32, height:u32, format:PixelFormat, bytes:&'a [u8],
}
impl<'a> Frame<'a> {
    pub fn new(id:u64,width:u32,height:u32,format:PixelFormat,bytes:&'a [u8])->Result<Self,OcrError>{
        let pixels=u64::from(width)*u64::from(height);
        if width==0||height==0||width>MAX_FRAME_SIDE||height>MAX_FRAME_SIDE||pixels>MAX_FRAME_PIXELS
            || usize::try_from(pixels).ok().and_then(|n|n.checked_mul(format.channels()))!=Some(bytes.len()) {
            return Err(OcrError::InvalidFrame);
        }
        Ok(Self{id,width,height,format,bytes})
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Rect { pub x:u32,pub y:u32,pub width:u32,pub height:u32 }
impl Rect{
    fn within(self,width:u32,height:u32)->bool{
        self.width>0&&self.height>0&&self.x.checked_add(self.width).is_some_and(|x|x<=width)
            &&self.y.checked_add(self.height).is_some_and(|y|y<=height)
    }
    fn union(self,other:Self)->Self{
        // All boxes were already validated inside one bounded frame.
        let x=self.x.min(other.x);let y=self.y.min(other.y);
        let right=(self.x+self.width).max(other.x+other.width);
        let bottom=(self.y+self.height).max(other.y+other.height);
        Self{x,y,width:right-x,height:bottom-y}
    }
}
pub struct Word { pub text:String,pub bounds:Rect,pub confidence:f32 }
// Do not accidentally place OCR text in a diagnostic Debug representation.
impl fmt::Debug for Word {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.debug_struct("Word").field("bounds",&self.bounds).field("confidence",&self.confidence).finish_non_exhaustive()}
}
#[derive(Debug)]
pub struct Line { pub bounds:Rect,pub words:Vec<Word> }
#[derive(Debug)]
pub struct Observation{
    pub frame_id:u64,pub frame_width:u32,pub frame_height:u32,pub crop:Rect,
    pub state:ReadState,pub lines:Vec<Line>,
}

/// No PATH search, auto-install, remote provider or fallback. The owner must
/// select a trusted, already installed provider and its local language data.
pub struct TesseractProvider { executable:PathBuf,tessdata:PathBuf,language:Language }
impl TesseractProvider {
    pub fn new(executable:PathBuf,tessdata:PathBuf,language:Language)->Result<Self,OcrError>{
        let provider=Self{executable,tessdata,language};provider.validate()?;Ok(provider)
    }
    fn validate(&self)->Result<(),OcrError>{
        let expected=if cfg!(windows){"tesseract.exe"}else{"tesseract"};
        if !self.executable.file_name().is_some_and(|n|n.eq_ignore_ascii_case(expected))
            || !ordinary_chain(&self.executable,false) || !ordinary_chain(&self.tessdata,true) {
            return Err(OcrError::InvalidProvider);
        }
        let data=self.tessdata.join(format!("{}.traineddata",self.language.code()));
        if !ordinary_chain(&data,false)||!fs::symlink_metadata(&data).is_ok_and(|m|m.len()>0&&m.len()<=MAX_MODEL_BYTES){
            return Err(OcrError::InvalidLanguageData);
        }
        Ok(())
    }
    fn command(&self,sparse:bool)->Command{
        let mut cmd=Command::new(&self.executable);
        // Fixed arguments: stdin and stdout only. No shell, arbitrary OCR
        // CLI flags, config filename, output file, external URL or process path.
        cmd.args(["stdin","stdout","--tessdata-dir"]).arg(&self.tessdata)
            .args(["-l",self.language.code(),"--psm",if sparse{"11"}else{"6"},"--dpi","300",
                "-c","tessedit_create_tsv=1","-c","tessedit_create_txt=0"])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .env_clear().env("OMP_THREAD_LIMIT","1").env("OMP_NUM_THREADS","1");
        if let Some(parent)=self.executable.parent(){cmd.current_dir(parent);}
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            // Only ordinary Windows runtime paths; do not inherit PATH, user
            // profile, credentials, proxy config or TESSDATA_PREFIX.
            if let Some(root)=std::env::var_os("SystemRoot"){cmd.env("SystemRoot",root);}
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        #[cfg(not(windows))] cmd.env("LC_ALL","C");
        cmd
    }
}
/// Validate an explicitly selected local input before opening it. In particular
/// UNC, device aliases, mapped drives and reparse components are not followed.
#[cfg(windows)]
pub fn fixed_local_file(path:&Path)->bool{ordinary_chain(path,false)}
fn ordinary_chain(path:&Path,last_dir:bool)->bool{
    if !path.is_absolute()||path.components().any(|c|matches!(c,Component::CurDir|Component::ParentDir))||
        path.components().collect::<PathBuf>().as_os_str()!=path.as_os_str(){return false;}
    #[cfg(windows)]{
        use std::{os::windows::ffi::OsStrExt,path::Prefix};
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(Component::Prefix(prefix))=path.components().next() else{return false;};
        if !matches!(prefix.kind(),Prefix::Disk(_)){return false;}
        let mut drive=PathBuf::from(prefix.as_os_str());drive.push("\\");
        let units:Vec<u16>=drive.as_os_str().encode_wide().chain([0]).collect();
        if unsafe{GetDriveTypeW(units.as_ptr())}!=3{return false;} // fixed local drive, not mapped/UNC
        for component in path.components(){
            if let Component::Normal(name)=component{
                let units:Vec<_>=name.encode_wide().collect();
                if units.is_empty()||units.iter().any(|c|matches!(*c,0..=31|34|42|58|60|62|63|124))||matches!(units.last(),Some(32|46)){return false;}
            }
        }
    }
    path.ancestors().all(|p|{
        let Ok(m)=fs::symlink_metadata(p) else{return false;};
        if m.file_type().is_symlink(){return false;}
        #[cfg(windows)]{
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes()&0x400!=0 {return false;}
        }
        if p==path&&!last_dir{m.is_file()}else{m.is_dir()}
    })
}
fn check_crop(frame:&Frame<'_>,crop:Rect)->Result<(),OcrError>{
    if !crop.within(frame.width,frame.height)||u64::from(crop.width)*u64::from(crop.height)>MAX_CROP_PIXELS{
        Err(OcrError::InvalidCrop)
    }else{Ok(())}
}
fn encode_crop(frame:&Frame<'_>,crop:Rect)->Result<Vec<u8>,OcrError>{
    check_crop(frame,crop)?;
    let channels=frame.format.channels();
    let mut rgb=Vec::with_capacity(crop.width as usize*crop.height as usize*3);
    for y in crop.y..crop.y+crop.height{
        let start=(y as usize*frame.width as usize+crop.x as usize)*channels;
        let row=&frame.bytes[start..start+crop.width as usize*channels];
        if channels==3{rgb.extend_from_slice(row);}
        else{
            for pixel in row.chunks_exact(4){
                if pixel[3]!=255{return Err(OcrError::TransparentCrop);}
                rgb.extend_from_slice(&pixel[..3]);
            }
        }
    }
    let mut bytes=Vec::new();
    {
        let mut encoder=png::Encoder::new(&mut bytes,crop.width,crop.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer=encoder.write_header().map_err(|_|OcrError::ImageEncoding)?;
        writer.write_image_data(&rgb).map_err(|_|OcrError::ImageEncoding)?;
    }
    if bytes.len()>MAX_PNG_BYTES{return Err(OcrError::ImageEncoding);}
    Ok(bytes)
}

/// Synchronous entrypoint intended for a dedicated local worker, never the UI.
/// Only the explicitly selected crop is encoded and sent to the trusted local
/// provider. Text and pixels are never persisted by this crate.
pub fn recognize(frame:&Frame<'_>,crop:Rect,provider:Option<&TesseractProvider>,approval:Approval)->Result<Observation,OcrError>{
    recognize_layout(frame,crop,provider,approval,false)
}
/// Read a deliberately selected full or cropped game panel with scattered labels.
pub fn recognize_sparse(frame:&Frame<'_>,crop:Rect,provider:Option<&TesseractProvider>,approval:Approval)->Result<Observation,OcrError>{
    recognize_layout(frame,crop,provider,approval,true)
}
fn recognize_layout(frame:&Frame<'_>,crop:Rect,provider:Option<&TesseractProvider>,approval:Approval,sparse:bool)->Result<Observation,OcrError>{
    if approval!=Approval::ReadOneCrop{return Err(OcrError::ConsentRequired);}
    check_crop(frame,crop)?;
    let provider=provider.ok_or(OcrError::Unavailable)?;
    provider.validate()?;
    if tokio::runtime::Handle::try_current().is_ok(){return Err(OcrError::WorkerContext);}
    let bytes=encode_crop(frame,crop)?;
    let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|OcrError::WorkerContext)?;
    let output=rt.block_on(capture(provider.command(sparse),&bytes,DEADLINE))?;
    parse_result(frame,crop,&output)
}

// Keep input and output moving concurrently, cap the collected bytes and
// entire child interaction, discard raw stderr, and kill/wait only our child.
async fn capture(command:Command,png:&[u8],deadline:Duration)->Result<Vec<u8>,OcrError>{
    let mut child=tokio::process::Command::from(command).kill_on_drop(true).spawn().map_err(|_|OcrError::ProviderStart)?;
    let mut stdin=child.stdin.take().ok_or(OcrError::ProviderFailed)?;
    let mut stdout=child.stdout.take().ok_or(OcrError::ProviderFailed)?.take(MAX_OUTPUT as u64+1);
    let result=tokio::time::timeout(deadline,async{
        let write=async move{
            stdin.write_all(png).await.map_err(|_|OcrError::ProviderFailed)?;
            stdin.shutdown().await.map_err(|_|OcrError::ProviderFailed)
        };
        let read=async move{
            let mut output=Vec::new();
            stdout.read_to_end(&mut output).await.map_err(|_|OcrError::ProviderFailed)?;
            if output.len()>MAX_OUTPUT{return Err(OcrError::OutputLimit);}
            Ok(output)
        };
        let (_,output)=tokio::try_join!(write,read)?;
        let status=child.wait().await.map_err(|_|OcrError::ProviderFailed)?;
        if !status.success(){return Err(OcrError::ProviderFailed);}
        Ok(output)
    }).await;
    let result=result.unwrap_or(Err(OcrError::TimedOut));
    if result.is_err(){
        let _=child.start_kill();
        let _=tokio::time::timeout(Duration::from_secs(1),child.wait()).await;
    }
    result
}

const TSV_HEADER:&str="level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext";
fn parse_result(frame:&Frame<'_>,crop:Rect,bytes:&[u8])->Result<Observation,OcrError>{
    check_crop(frame,crop)?;
    if bytes.len()>MAX_OUTPUT{return Err(OcrError::OutputLimit);}
    let text=std::str::from_utf8(bytes).map_err(|_|OcrError::InvalidOutput)?;
    if !text.ends_with('\n'){return Err(OcrError::InvalidOutput);}
    let mut rows=text.lines();
    if rows.next()!=Some(TSV_HEADER){return Err(OcrError::InvalidOutput);}
    let mut lines:Vec<Line>=Vec::new();
    let mut last_key=None;
    let mut last_word=0u32;
    let mut word_count=0;let mut text_count=0;
    let mut page_seen=false;
    for (row_index,row) in rows.enumerate(){
        if row_index>=MAX_ROWS{return Err(OcrError::OutputLimit);}
        let fields:Vec<_>=row.splitn(12,'\t').collect();
        if fields.len()!=12{return Err(OcrError::InvalidOutput);}
        let mut n=[0u32;10];
        for (target,raw) in n.iter_mut().zip(&fields[..10]){
            if raw.is_empty()||!raw.bytes().all(|b|b.is_ascii_digit()){return Err(OcrError::InvalidOutput);}
            *target=raw.parse().map_err(|_|OcrError::InvalidOutput)?;
        }
        let [level,page,block,paragraph,line,word,x,y,width,height]=n;
        if page!=1||!(1..=5).contains(&level){return Err(OcrError::InvalidOutput);}
        let local=Rect{x,y,width,height};
        if !local.within(crop.width,crop.height){return Err(OcrError::InvalidOutput);}
        let recognized=fields[11];
        if level==1{
            if page_seen||row_index!=0||[block,paragraph,line,word]!=[0;4]||local!=(Rect{x:0,y:0,width:crop.width,height:crop.height}){
                return Err(OcrError::InvalidOutput);
            }
            page_seen=true;
        }
        if !page_seen{return Err(OcrError::InvalidOutput);}
        if level<5{
            if fields[10]!="-1"||!recognized.is_empty(){return Err(OcrError::InvalidOutput);}
            continue;
        }
        if block==0||paragraph==0||line==0||word==0{return Err(OcrError::InvalidOutput);}
        let confidence:f32=fields[10].parse().map_err(|_|OcrError::InvalidOutput)?;
        if !confidence.is_finite()||!(0.0..=100.0).contains(&confidence)||recognized.trim().is_empty()
            || recognized.chars().any(|c|c.is_control())||recognized.len()>MAX_WORD_BYTES{
            return Err(OcrError::InvalidOutput);
        }
        // Keep Tesseract's word order, refuse duplicate or backwards line/word
        // evidence, and translate from crop coordinates to the original frame.
        let key=(block,paragraph,line);
        let bounds=Rect{x:crop.x+x,y:crop.y+y,width,height};
        if Some(key)!=last_key{
            if last_key.is_some_and(|previous|key<=previous)||word!=1{return Err(OcrError::InvalidOutput);}
            if lines.len()>=MAX_LINES{return Err(OcrError::OutputLimit);}
            lines.push(Line{bounds,words:Vec::new()});
            last_key=Some(key);last_word=0;
        }
        if last_word.checked_add(1)!=Some(word){return Err(OcrError::InvalidOutput);}
        last_word=word;
        word_count+=1;text_count+=recognized.len();
        if word_count>MAX_WORDS||text_count>MAX_TEXT_BYTES{return Err(OcrError::OutputLimit);}
        let current=lines.last_mut().ok_or(OcrError::InvalidOutput)?;
        current.bounds=current.bounds.union(bounds);
        current.words.push(Word{text:recognized.to_owned(),bounds,confidence});
    }
    if !page_seen{return Err(OcrError::InvalidOutput);}
    Ok(Observation{frame_id:frame.id,frame_width:frame.width,frame_height:frame.height,crop,
        state:if lines.is_empty(){ReadState::NoText}else{ReadState::Text},lines})
}

fn synthetic_digits()->(u32,u32,Vec<u8>){
        let patterns=[[4,12,4,4,4,4,14],[14,17,1,2,4,8,31],[30,1,1,14,1,1,30],
            [2,6,10,18,31,2,2],[31,16,16,30,1,1,30]];
        let scale=10usize;let width=5*6*scale+40;let height=7*scale+40;
        let mut pixels=vec![255;width*height*3];
        for (i,glyph) in patterns.iter().enumerate(){
            for (row,pattern) in glyph.iter().enumerate(){for col in 0..5{
                if pattern&(1<<(4-col))!=0{
                    for dy in 0..scale{for dx in 0..scale{
                        let x=20+(i*6+col)*scale+dx;let y=20+row*scale+dy;
                        let p=(y*width+x)*3;pixels[p..p+3].fill(0);
                    }}
                }
            }}
        }
        (width as u32,height as u32,pixels)
    }

/// Packaged readback: validate that the explicitly selected local model can recognize
/// our own deterministic bitmap, without Android, network or filesystem capture.
pub fn check_digits(provider:&TesseractProvider)->bool{
    let (w,h,pixels)=synthetic_digits();
    let Ok(f)=Frame::new(1,w,h,PixelFormat::Rgb8,&pixels)else{return false;};
    recognize(&f,Rect{x:0,y:0,width:w,height:h},Some(provider),Approval::ReadOneCrop)
      .is_ok_and(|r| r.lines.into_iter().flat_map(|l|l.words).map(|w|w.text).collect::<String>()=="12345")
}
#[cfg(test)]
mod tests{
    use super::*;
    const FRAME_PIXELS:[u8;20*20*3]=[0;20*20*3];
    fn frame()->Frame<'static>{Frame::new(73,20,20,PixelFormat::Rgb8,&FRAME_PIXELS).unwrap()}
    fn region()->Rect{Rect{x:3,y:4,width:12,height:10}}
    fn page()->String{format!("{TSV_HEADER}\n1\t1\t0\t0\t0\t0\t0\t0\t12\t10\t-1\t\n")}
    #[test]
    fn geometry_length_consent_and_no_provider_fail_closed(){
        assert!(Frame::new(0,0,20,PixelFormat::Rgb8,&[]).is_err());
        assert!(Frame::new(0,u32::MAX,20,PixelFormat::Rgb8,&[]).is_err());
        assert!(Frame::new(0,20,20,PixelFormat::Rgba8,&FRAME_PIXELS).is_err());
        assert_eq!(recognize(&frame(),region(),None,Approval::Denied).unwrap_err(),OcrError::ConsentRequired);
        assert_eq!(recognize(&frame(),region(),None,Approval::ReadOneCrop).unwrap_err(),OcrError::Unavailable);
        assert_eq!(recognize(&frame(),Rect{x:u32::MAX,..region()},None,Approval::ReadOneCrop).unwrap_err(),OcrError::InvalidCrop);
        let alpha=[0u8;16];let transparent=Frame::new(1,2,2,PixelFormat::Rgba8,&alpha).unwrap();
        assert_eq!(encode_crop(&transparent,Rect{x:0,y:0,width:2,height:2}).unwrap_err(),OcrError::TransparentCrop);
    }
    #[test]
    fn only_selected_pixels_are_encoded(){
        let mut rgb=[0u8;18];
        rgb[3..6].copy_from_slice(&[21,22,23]);
        rgb[12..15].copy_from_slice(&[31,32,33]);
        let frame=Frame::new(8,3,2,PixelFormat::Rgb8,&rgb).unwrap();
        let png=encode_crop(&frame,Rect{x:1,y:0,width:1,height:2}).unwrap();
        let mut reader=png::Decoder::new(png.as_slice()).read_info().unwrap();
        let mut pixels=vec![0;reader.output_buffer_size()];let info=reader.next_frame(&mut pixels).unwrap();
        assert_eq!((info.width,info.height),(1,2));
        assert_eq!(&pixels[..info.buffer_size()],&[21,22,23,31,32,33]);
    }
    #[test]
    fn tsv_words_and_line_box_are_frame_relative_and_text_not_in_debug(){
        let input=page()+"5\t1\t1\t1\t1\t1\t1\t2\t3\t4\t95.5\tPRIVATE\n5\t1\t1\t1\t1\t2\t6\t3\t2\t1\t70\t123\n";
        let output=parse_result(&frame(),region(),input.as_bytes()).unwrap();
        assert_eq!((output.frame_id,output.frame_width,output.frame_height,output.state),(73,20,20,ReadState::Text));
        assert_eq!(output.lines[0].words[0].text,"PRIVATE");
        assert_eq!(output.lines[0].words[0].bounds,Rect{x:4,y:6,width:3,height:4});
        assert_eq!(output.lines[0].bounds,Rect{x:4,y:6,width:7,height:4});
        assert!(!format!("{output:?}").contains("PRIVATE"));
        assert_eq!(parse_result(&frame(),region(),page().as_bytes()).unwrap().state,ReadState::NoText);
    }
    #[test]
    fn refuses_unknown_truncated_oversized_and_inconsistent_provider_results(){
        for row in [
            "5\t1\t1\t1\t1\t1\t10\t1\t3\t4\t95\tX\n",
            "5\t1\t1\t1\t1\t1\t1\t2\t0\t4\t95\tX\n",
            "5\t2\t1\t1\t1\t1\t1\t2\t3\t4\t95\tX\n",
            "5\t1\t1\t1\t1\t2\t1\t2\t3\t4\t95\tX\n",
            "5\t1\t1\t1\t1\t1\t1\t2\t3\t4\tNaN\tX\n",
            "5\t1\t1\t1\t1\t1\t1\t2\t3\t4\t95\tX\tY\n",
            "5\t1\t1\t1\t1\t1\t1\t2\t3\t4\t95\tX",
        ]{assert!(parse_result(&frame(),region(),(page()+row).as_bytes()).is_err(),"accepted {row:?}");}
        assert_eq!(parse_result(&frame(),region(),&vec![b'X';MAX_OUTPUT+1]).unwrap_err(),OcrError::OutputLimit);
        assert!(parse_result(&frame(),region(),TSV_HEADER.as_bytes()).is_err());
        assert!(TesseractProvider::new(PathBuf::from("tesseract"),PathBuf::from("tessdata"),Language::English).is_err());
    }
    #[test]
    fn fixture_child(){
        let Ok(mode)=std::env::var("LAP_OCR_FIXTURE_CHILD")else{return;};
        match mode.as_str(){
            "stall"=>std::thread::sleep(Duration::from_secs(10)),
            "flood"=>print!("{}", "X".repeat(MAX_OUTPUT+1024)),
            "error"=>std::process::exit(5),
            _=>panic!("unknown fixture"),
        }
    }
    fn fixture_command(mode:&str)->Command{
        let mut cmd=Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact","tests::fixture_child","--nocapture"]).env("LAP_OCR_FIXTURE_CHILD",mode)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());cmd
    }
    #[test]
    fn subprocess_stops_on_timeout_output_limit_or_failure(){
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (case,deadline,error) in [("stall",Duration::from_millis(100),OcrError::TimedOut),
            ("flood",Duration::from_secs(5),OcrError::OutputLimit),("error",Duration::from_secs(5),OcrError::ProviderFailed)]{
            assert_eq!(rt.block_on(capture(fixture_command(case),&[],deadline)).unwrap_err(),error);
        }
    }
    // Not silently skipped: run this opt-in installed-provider test only when
    // both exact local paths are explicitly selected for the synthetic fixture.
    #[test]
    #[ignore="requires explicitly selected preinstalled Tesseract and English tessdata"]
    fn real_tesseract_recognizes_synthetic_digits(){
        let provider=TesseractProvider::new(PathBuf::from(std::env::var_os("LAP_TEST_TESSERACT_EXE").expect("select a real local tesseract")),
            PathBuf::from(std::env::var_os("LAP_TEST_TESSDATA_DIR").expect("select local tessdata")),Language::English).unwrap();
        let (width,height,pixels)=synthetic_digits();
        let frame=Frame::new(810,width,height,PixelFormat::Rgb8,&pixels).unwrap();
        let result=recognize(&frame,Rect{x:0,y:0,width,height},Some(&provider),Approval::ReadOneCrop).unwrap();
        assert_eq!(result.state,ReadState::Text);
        let text=result.lines.iter().flat_map(|line|line.words.iter().map(|word|word.text.as_str())).collect::<String>();
        assert_eq!(text,"12345");
        assert_eq!(result.frame_id,810);
        for line in result.lines{for word in line.words{assert!(word.bounds.within(width,height));}}
    }
}
