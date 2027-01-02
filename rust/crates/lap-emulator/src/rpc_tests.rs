//! Local wire integration only. This server is compiled and started exclusively
//! by unit tests, with synthetic images and test auth. No Android process is used.
use super::*;
use prost::Message;
use proto::emulator_controller_server::{EmulatorController, EmulatorControllerServer};
use std::net::TcpListener;
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Response, Status};

const AUTH: &str = "Bearer MOCK_ONLY_0123456789012345";
const IMAGE: &[u8] = include_bytes!("test_frame.png");

#[derive(Debug, PartialEq)]
enum Call {
    Status(bool),
    Image(i32, u32, u32, u32),
    Touch(i32, i32, i32, i32, i32),
    Key(String, i32),
    Shutdown(i32),
}

#[derive(Default)]
struct State {
    calls: Vec<Call>,
    rotation: Option<i32>,
    open_status: bool,
    fail_next_down: bool,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<State>>);

fn authorized<T>(request: &Request<T>) -> bool {
    request.metadata().get("authorization").and_then(|v| v.to_str().ok()) == Some(AUTH)
}
fn require_auth<T>(request: &Request<T>) -> Result<(), Status> {
    if authorized(request) { Ok(()) }
    else { Err(Status::unauthenticated("mock private details")) }
}

#[tonic::async_trait]
impl EmulatorController for Fake {
    async fn get_status(&self, request: Request<Empty>) -> Result<Response<EmulatorStatus>, Status> {
        let authenticated = authorized(&request);
        let mut state = self.0.lock().unwrap();
        state.calls.push(Call::Status(authenticated));
        if !state.open_status { require_auth(&request)?; }
        Ok(Response::new(EmulatorStatus { booted: true, ..Default::default() }))
    }

    async fn get_screenshot(&self, request: Request<ImageFormat>) -> Result<Response<Image>, Status> {
        require_auth(&request)?;
        let fmt = request.into_inner();
        let mut state = self.0.lock().unwrap();
        state.calls.push(Call::Image(fmt.format, fmt.display, fmt.width, fmt.height));
        Ok(Response::new(Image {
            image: IMAGE.to_vec(), width: 2, height: 3,
            format: Some(ImageFormat { format: 0, display: 0, width: 2, height: 3,
                rotation: state.rotation.map(|rotation| proto::Rotation { rotation }), ..Default::default() }),
        }))
    }

    async fn send_touch(&self, request: Request<TouchEvent>) -> Result<Response<Empty>, Status> {
        require_auth(&request)?;
        let data = request.into_inner();
        if data.touches.len() != 1 { return Err(Status::invalid_argument("expected one touch")); }
        let touch = &data.touches[0];
        let mut state = self.0.lock().unwrap();
        state.calls.push(Call::Touch(data.display, touch.x, touch.y, touch.identifier, touch.pressure));
        if touch.pressure != 0 && state.fail_next_down {
            state.fail_next_down = false;
            return Err(Status::unavailable("mock private details"));
        }
        Ok(Response::new(Empty {}))
    }

    async fn send_key(&self, request: Request<KeyboardEvent>) -> Result<Response<Empty>, Status> {
        require_auth(&request)?;
        let key = request.into_inner();
        self.0.lock().unwrap().calls.push(Call::Key(key.key, key.event_type));
        Ok(Response::new(Empty {}))
    }

    async fn set_vm_state(&self, request: Request<VmRunState>) -> Result<Response<Empty>, Status> {
        require_auth(&request)?;
        self.0.lock().unwrap().calls.push(Call::Shutdown(request.into_inner().state));
        Ok(Response::new(Empty {}))
    }
}

struct Mock {
    state: Arc<Mutex<State>>,
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Mock {
    fn start() -> Self {
        // Match the exact literal loopback used by our client, never a public
        // interface or fixed port. No external service or emulator is contacted.
        let socket = TcpListener::bind("[::1]:0").expect("IPv6 loopback is required for the emulator transport");
        let port = socket.local_addr().unwrap().port();
        socket.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(State { rotation: Some(0), ..Default::default() }));
        let service = Fake(state.clone());
        let (shutdown, receiver) = oneshot::channel();
        let thread = thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let socket = tokio::net::TcpListener::from_std(socket).unwrap();
                let server = tonic::transport::Server::builder()
                    .add_service(EmulatorControllerServer::new(service))
                    .serve_with_incoming_shutdown(TcpListenerStream::new(socket), async { let _ = receiver.await; });
                // Bound cleanup as well as requests, even if a test panics.
                let _ = tokio::time::timeout(Duration::from_secs(30), server).await;
            });
        });
        Self { state, port, shutdown: Some(shutdown), thread: Some(thread) }
    }
    fn session(&self, auth: &str) -> Session {
        let mut authorization = MetadataValue::<Ascii>::try_from(auth.to_owned()).unwrap();
        authorization.set_sensitive(true);
        Session { port: self.port, authorization, #[cfg(target_os = "linux")] listener:Some((std::process::id(),std::net::SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(),self.port))), #[cfg(windows)] win_binding:Some((windows_listener::Binding {addr:std::net::SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(),self.port),pid:std::process::id()},WindowOwner::Fixture)), #[cfg(windows)] registration_pid:Some(std::process::id()) }
    }
    fn calls(&self) -> Vec<Call> {
        std::mem::take(&mut self.state.lock().unwrap().calls)
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() { let _ = shutdown.send(()); }
        if let Some(thread) = self.thread.take() { let _ = thread.join(); }
    }
}

#[test]
fn actual_grpc_auth_probe_and_screenshot() {
    let mock = Mock::start();
    let session = mock.session(AUTH);
    // The unauthenticated probe must be rejected, then the authorized status
    // must succeed before we regard the endpoint as trustworthy.
    let frame = run_rpc(session.clone(), |mut rpc| async move {
        rpc.prove_auth().await?;
        rpc.image().await.map(|(frame, _)| frame)
    }).unwrap();
    assert_eq!((frame.width, frame.height), (2, 3));
    assert_eq!(frame.png, IMAGE);
    assert_eq!(mock.calls(), [Call::Status(false), Call::Status(true), Call::Image(0,0,0,0)]);

    // Invalid metadata is not accepted, and remote status text isn't surfaced.
    let wrong = run_rpc(mock.session("Bearer MOCK_WRONG"), |mut rpc| async move { rpc.prove_auth().await }).unwrap_err();
    assert!(!wrong.to_string().contains("MOCK_WRONG"));
    assert!(!wrong.to_string().contains("private details"));
    assert_eq!(mock.calls(), [Call::Status(false), Call::Status(false)]);

    // Open status endpoint must fail closed even with a valid token.
    mock.state.lock().unwrap().open_status = true;
    assert!(run_rpc(session, |mut rpc| async move { rpc.prove_auth().await }).is_err());
    assert_eq!(mock.calls(), [Call::Status(false)]);
}

#[test]
fn actual_grpc_touch_bounds_rotation_and_navigation() {
    let mock = Mock::start();
    let session = mock.session(AUTH);
    run_rpc(session.clone(), |mut rpc| async move {
        rpc.tap(1,2).await?;
        rpc.swipe(0,0,1,2,50).await?;
        rpc.key(ControlKey::Back).await?;
        rpc.key(ControlKey::Home).await?;
        rpc.shutdown().await
    }).unwrap();
    assert_eq!(mock.calls(), [
        Call::Image(0,0,0,0), Call::Touch(0,1,2,0,1), Call::Touch(0,1,2,0,0),
        Call::Image(0,0,0,0), Call::Touch(0,0,0,0,1), Call::Touch(0,1,2,0,1), Call::Touch(0,1,2,0,0),
        Call::Key("GoBack".into(),2), Call::Key("GoHome".into(),2), Call::Shutdown(5),
    ]);
    assert!(run_rpc(session.clone(), |mut rpc| async move { rpc.tap(2,0).await }).is_err());
    assert_eq!(mock.calls(), [Call::Image(0,0,0,0)]);
    assert!(run_rpc(session.clone(), |mut rpc| async move { rpc.swipe(0,0,1,3,50).await }).is_err());
    assert_eq!(mock.calls(), [Call::Image(0,0,0,0)]);

    mock.state.lock().unwrap().rotation = Some(1);
    assert!(run_rpc(session.clone(), |mut rpc| async move { rpc.tap(0,0).await }).is_err());
    assert_eq!(mock.calls(), [Call::Image(0,0,0,0)]);
    mock.state.lock().unwrap().rotation = None;
    assert!(run_rpc(session.clone(), |mut rpc| async move { rpc.swipe(0,0,1,2,50).await }).is_err());
    assert_eq!(mock.calls(), [Call::Image(0,0,0,0)]);

    // An uncertain press still issues a best-effort release.
    { let mut state = mock.state.lock().unwrap(); state.rotation = Some(0); state.fail_next_down = true; }
    let failure = run_rpc(session, |mut rpc| async move { rpc.tap(1,2).await }).unwrap_err();
    assert!(!failure.to_string().contains("private details"));
    assert_eq!(mock.calls(), [Call::Image(0,0,0,0), Call::Touch(0,1,2,0,1), Call::Touch(0,1,2,0,0)]);
}

#[test]
fn pinned_aosp_protobuf_field_numbers() {
    // Independent literal encodings prevent the test server/client agreeing
    // with each other on inadvertently renumbered fields. Pinned AOSP source
    // is attributed in proto/emulator_controller.proto.
    assert_eq!(EmulatorStatus { version:"v".into(), uptime:1, booted:true }.encode_to_vec(), [0x0a,1,b'v',0x10,1,0x18,1]);
    assert_eq!(ImageFormat { format:0, rotation:Some(proto::Rotation { rotation:0 }), width:2, height:3, display:1, ..Default::default() }.encode_to_vec(), [0x12,0,0x18,2,0x20,3,0x28,1]);
    assert_eq!(Image { format:None,width:2,height:3,image:vec![0xab] }.encode_to_vec(), [0x10,2,0x18,3,0x22,1,0xab]);
    assert_eq!(TouchEvent { touches:vec![Touch { x:1,y:2,identifier:3,pressure:1 }], display:4 }.encode_to_vec(), [0x0a,8,0x08,1,0x10,2,0x18,3,0x20,1,0x10,4]);
    assert_eq!(KeyboardEvent { event_type:2,key:"GoBack".into(),..Default::default() }.encode_to_vec(), [0x10,2,0x22,6,b'G',b'o',b'B',b'a',b'c',b'k']);
    assert_eq!(VmRunState { state:5 }.encode_to_vec(), [0x08,5]);
}

#[test]
fn private_listener_preflight_checks_only_declared_ipv6_loopback() {
    let listener=TcpListener::bind("[::1]:0").unwrap();
    let port=listener.local_addr().unwrap().port();
    let session=Session{port,authorization:MetadataValue::from_static(AUTH), #[cfg(target_os = "linux")] listener:Some((std::process::id(),listener.local_addr().unwrap())), #[cfg(windows)] win_binding:Some((windows_listener::Binding{addr:listener.local_addr().unwrap(),pid:std::process::id()},WindowOwner::Fixture)), #[cfg(windows)] registration_pid:Some(std::process::id())};
    assert!(startup_listener_ready(&session,Instant::now()+Duration::from_secs(2)).unwrap());
    drop(listener);
    assert!(!startup_listener_ready(&session,Instant::now()+Duration::from_secs(2)).unwrap());
    assert!(!startup_listener_ready(&session,Instant::now()).unwrap());
}

#[cfg(windows)]
#[test]
fn changed_or_missing_windows_listener_refuses_before_authenticated_rpc(){
    let mock=Mock::start();
    let mut session=mock.session(AUTH);
    session.win_binding.as_mut().unwrap().0.pid=0;
    assert!(run_rpc(session,|mut rpc|async move{rpc.status().await}).is_err());
    let mut session=mock.session(AUTH);
    session.win_binding=None;
    assert!(run_rpc(session,|mut rpc|async move{rpc.status().await}).is_err());
    assert!(mock.calls().is_empty());
}
