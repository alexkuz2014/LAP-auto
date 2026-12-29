[CmdletBinding(DefaultParameterSetName='Stage')]
param(
 [Parameter(Mandatory, ParameterSetName='Build')][switch]$Build,
 [Parameter(Mandatory, ParameterSetName='Stage')][string]$OutputDirectory
)
# Release CI only. No upstream installers or package managers on the owner's computer.
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows -or -not [Environment]::Is64BitOperatingSystem) {throw 'Windows x64 release runner required'}
function Need-Hash([string]$File,[string]$Expected) {
 if((Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash -ine $Expected){throw "Hash mismatch: $([IO.Path]::GetFileName($File))"}
}
function Native([string]$Command,[string[]]$Arguments) {
 & $Command @Arguments | Out-Host
 if($LASTEXITCODE -ne 0){throw "$Command failed (exit $LASTEXITCODE)"}
}
function Fetch([string]$Uri,[string]$File,[string]$Sha) {
 Invoke-WebRequest -Uri $Uri -OutFile $File -MaximumRetryCount 3 -TimeoutSec 120
 Need-Hash $File $Sha
}
$eng='7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2'
$rus='e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225'
$models='https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/65727574dfcd264acbb0c3e07860e4e9e9b22185'
if ($Build) {
 if (-not $env:GITHUB_ENV -or -not $env:RUNNER_TEMP) {throw 'Release-runner build step; not a local installer'}
 $work=Join-Path $env:RUNNER_TEMP ('lap-ocr-'+[guid]::NewGuid().ToString('N'))
 $install=Join-Path $work prefix
 $stage=Join-Path $work stage
 $ocr=Join-Path $stage ocr
 $notices=Join-Path $stage notices
 $data=Join-Path $ocr tessdata
 foreach($d in @($work,$install,$stage,$ocr,$notices,$data)){[IO.Directory]::CreateDirectory($d)|Out-Null}
 $components=@(
  @('zlib','madler/zlib','99623ef7097352da7993ba614161fd6a311e046e','f0d590dd90243a12f551ee13359bf6c634249c55b316fa2b7dbecabe7ae9a904','LICENSE'),
  @('libpng','pnggroup/libpng','v1.6.59','2540302a1844ad2b2b501977abecfa850f265f97b78f065a712ab4074a89f5b5','LICENSE'),
  @('leptonica','DanBloomberg/leptonica','13275a278eb55b5746e33f95fbf5a2c8f604b3ab','e72242133adf678e8584081a506ca3a665c8f6f6de8c3fe7b47d1d5fcf9a4ce4','leptonica-license.txt'),
  @('tesseract','tesseract-ocr/tesseract','fd17c671c51d6f752f5497345b8cd789297042a6','4db5e15f270712bb7a86926c478a2bcf2aea4cd90f7ff20f333237742f8b3547','LICENSE')
 )
 $sources=@{}
 $record=@('LAP-auto standalone OCR; statically linked from the following unmodified upstream sources.')
 foreach($c in $components) {
  $n,$repo,$ref,$sha,$lic=$c
  $tgz=Join-Path $work "$n.tar.gz";$src=Join-Path $work "src-$n"
  [IO.Directory]::CreateDirectory($src)|Out-Null
  $url="https://codeload.github.com/$repo/tar.gz/$ref"
  Fetch $url $tgz $sha
  Native 'tar.exe' @('-xf',$tgz,'-C',$src,'--strip-components','1')
  $sources[$n]=$src
  Copy-Item -LiteralPath (Join-Path $src $lic) -Destination (Join-Path $notices "$n-LICENSE.txt")
  foreach($d in @('AUTHORS','LICENSES')) {
   if(Test-Path -LiteralPath (Join-Path $src $d)){Copy-Item -LiteralPath (Join-Path $src $d) -Destination (Join-Path $notices "$n-$d") -Recurse}
  }
  $record += "$n $url SHA256 $sha"
 }
 $prefix=$install.Replace('\','/')
 $common=@('-A','x64','-DCMAKE_INSTALL_LIBDIR=lib',"-DCMAKE_INSTALL_PREFIX=$prefix","-DCMAKE_PREFIX_PATH=$prefix",
  '-DBUILD_SHARED_LIBS=OFF','-DCMAKE_POLICY_DEFAULT_CMP0091=NEW','-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded',
  '-DCMAKE_DISABLE_FIND_PACKAGE_PkgConfig=ON','-DCMAKE_FIND_USE_PACKAGE_REGISTRY=OFF','-DCMAKE_FIND_USE_SYSTEM_PACKAGE_REGISTRY=OFF')
 function Build-Component([string]$Name,[string[]]$Options) {
  $dir=Join-Path $work "build-$Name"
  $cmakeArgs=@('-S',$sources[$Name],'-B',$dir)+$common+$Options
  Native 'cmake.exe' $cmakeArgs
  Native 'cmake.exe' @('--build',$dir,'--config','Release','--parallel','3')
  Native 'cmake.exe' @('--install',$dir,'--config','Release')
 }
 function OneLib([string]$Pattern) {
  $libs=@(Get-ChildItem -LiteralPath (Join-Path $install 'lib') -File -Filter $Pattern)
  if($libs.Count -ne 1){throw "Expected exactly one $Pattern static library"}
  return $libs[0].FullName.Replace('\','/')
 }
 Build-Component 'zlib' @('-DZLIB_BUILD_TESTING=OFF','-DZLIB_BUILD_STATIC=ON','-DZLIB_BUILD_SHARED=OFF')
 $z=OneLib '*z*.lib'
 $zarg=@("-DZLIB_LIBRARY:FILEPATH=$z","-DZLIB_LIBRARY_RELEASE:FILEPATH=$z","-DZLIB_INCLUDE_DIR:PATH=$prefix/include")
 Build-Component 'libpng' ($zarg+@('-DPNG_SHARED=OFF','-DPNG_STATIC=ON','-DPNG_TESTS=OFF','-DPNG_TOOLS=OFF','-DPNG_EXECUTABLES=OFF'))
 $png=OneLib '*png*_static.lib'
 Build-Component 'leptonica' ($zarg+@("-DPNG_LIBRARY:FILEPATH=$png","-DPNG_LIBRARY_RELEASE:FILEPATH=$png","-DPNG_PNG_INCLUDE_DIR:PATH=$prefix/include",
  '-DSW_BUILD=OFF','-DBUILD_PROG=OFF','-DSTRICT_CONF=ON','-DENABLE_PNG=ON','-DENABLE_ZLIB=ON',
  '-DENABLE_GIF=OFF','-DENABLE_JPEG=OFF','-DENABLE_TIFF=OFF','-DENABLE_WEBP=OFF','-DENABLE_OPENJPEG=OFF'))
 Build-Component 'tesseract' @("-DLeptonica_DIR=$prefix/lib/cmake/leptonica",'-DWIN32_MT_BUILD=ON',
  '-DBUILD_TRAINING_TOOLS=OFF','-DBUILD_TESTS=OFF','-DOPENMP_BUILD=OFF','-DGRAPHICS_DISABLED=ON','-DENABLE_NATIVE=OFF',
  '-DDISABLED_LEGACY_ENGINE=ON','-DDISABLE_CURL=ON','-DDISABLE_ARCHIVE=ON','-DDISABLE_TIFF=ON',
  '-DINSTALL_CONFIGS=OFF','-DENABLE_CCACHE=OFF','-DCMAKE_DISABLE_FIND_PACKAGE_OpenCL=ON')
 $exe=Join-Path $ocr 'tesseract.exe'
 Copy-Item -LiteralPath (Join-Path $install 'bin/tesseract.exe') -Destination $exe
 $vswhere=Join-Path ([Environment]::GetEnvironmentVariable('ProgramFiles(x86)')) 'Microsoft Visual Studio/Installer/vswhere.exe'
 $vs=(& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
 if(-not $vs){throw 'Cannot audit PE imports without MSVC'}
 $dump=(Get-ChildItem -Path (Join-Path $vs 'VC/Tools/MSVC/*/bin/Hostx64/x64/dumpbin.exe')|Sort-Object FullName -Descending|Select-Object -First 1).FullName
 $imports=@(& $dump /NOLOGO /DEPENDENTS $exe)
 if($LASTEXITCODE -ne 0){throw 'PE import audit failed'}
 $names=@($imports|ForEach-Object {$s=$_.Trim();if($s -match '^[A-Za-z0-9._+-]+\.dll$'){$s.ToLowerInvariant()}})
 $os=@('kernel32.dll','kernelbase.dll','ntdll.dll','user32.dll','gdi32.dll','advapi32.dll','shell32.dll','ole32.dll',
  'oleaut32.dll','comdlg32.dll','ws2_32.dll','bcrypt.dll','crypt32.dll','shlwapi.dll','version.dll','winmm.dll','userenv.dll')
 if(-not ($names -contains 'kernel32.dll')){throw 'Missing Windows import inventory'}
 foreach($name in $names){if($name -notin $os -and $name -notmatch '^(api|ext)-ms-win-[a-z0-9-]+\.dll$'){throw "Unexpected external OCR dependency: $name"}}
 $record += 'System imports: '+($names -join ', ')
 Fetch "$models/eng.traineddata" (Join-Path $data 'eng.traineddata') $eng
 Fetch "$models/rus.traineddata" (Join-Path $data 'rus.traineddata') $rus
 Fetch "$models/LICENSE" (Join-Path $notices 'tessdata_fast-LICENSE.txt') 'cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30'
 $record += "$models eng SHA256 $eng; rus SHA256 $rus"
 $hash=(Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash.ToLowerInvariant()
 $record += "Built OCR exe SHA256 $hash"
 $record|Set-Content -LiteralPath (Join-Path $notices 'PROVENANCE.txt') -Encoding utf8
 $langs=@(& $exe --tessdata-dir $data --list-langs)
 if($LASTEXITCODE -ne 0 -or 'eng' -notin $langs -or 'rus' -notin $langs){throw 'Both OCR languages must be available'}
 "LAP_BUNDLED_OCR_SHA256=$hash"|Out-File -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Append
 "LAP_FIELD_OCR_STAGE=$stage"|Out-File -LiteralPath $env:GITHUB_ENV -Encoding utf8 -Append
 Write-Host "Verified native OCR prepared ($hash), ready for Rust compile."
} else {
 $out=(Resolve-Path -LiteralPath $OutputDirectory).Path
 if(-not(Test-Path -LiteralPath (Join-Path $out 'lap-auto.exe') -PathType Leaf)){throw 'Fresh package with lap-auto.exe required'}
 if(-not $env:LAP_FIELD_OCR_STAGE -or $env:LAP_BUNDLED_OCR_SHA256 -notmatch '^[a-fA-F0-9]{64}$'){throw 'Run -Build before compiling Rust'}
 $stage=$env:LAP_FIELD_OCR_STAGE;$src=Join-Path $stage 'ocr'
 Need-Hash (Join-Path $src 'tesseract.exe') $env:LAP_BUNDLED_OCR_SHA256
 Need-Hash (Join-Path $src 'tessdata/eng.traineddata') $eng
 Need-Hash (Join-Path $src 'tessdata/rus.traineddata') $rus
 $dest=Join-Path $out 'ocr';$notices=Join-Path $out 'docs/field-ocr'
 if((Test-Path -LiteralPath $dest) -or (Test-Path -LiteralPath $notices)){throw 'Refusing to overwrite an existing OCR package'}
 [IO.Directory]::CreateDirectory((Join-Path $dest 'tessdata'))|Out-Null
 Copy-Item -LiteralPath (Join-Path $src 'tesseract.exe') -Destination $dest
 foreach($lang in @('eng','rus')){Copy-Item -LiteralPath (Join-Path $src "tessdata/$lang.traineddata") -Destination (Join-Path $dest 'tessdata')}
 [IO.Directory]::CreateDirectory((Join-Path $out 'docs'))|Out-Null
 Copy-Item -LiteralPath (Join-Path $stage 'notices') -Destination $notices -Recurse
}
