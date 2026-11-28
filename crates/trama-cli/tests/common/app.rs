//! The open app of the tests, without a window (#139): the runtime of the test's instance, opened
//! as the desktop app opens it, the owner of the instance's socket, with the Anthropic on the
//! test's server.

use std::path::Path;

use trama_runtime::ipc::Server;
use trama_runtime::{FileSampler, Instance, KeyFile, Options, Runtime};

use super::{Cli, KEY, TestServer, default_catalog};

/// The app's runtime and its socket, until the test drops it.
pub struct App {
    pub runtime: Runtime,
    pub socket: Server,
}

impl App {
    /// Opens the app on the instance of `cli`, the one its `trama` uses.
    pub async fn open(cli: &Cli, server: &TestServer) -> Self {
        server.always("GET", "/v1/models", default_catalog());
        let runtime = Runtime::open_with(Instance::at(cli.instance()), options(cli, server))
            .await
            .unwrap();
        let socket = Server::start(runtime.clone())
            .unwrap()
            .expect("nobody else owns the socket of the test's instance");
        Self { runtime, socket }
    }
}

fn options(cli: &Cli, server: &TestServer) -> Options {
    let base_url = server.base_url();
    let home = cli.home();
    let no_agent = cli.dir.path().join("agent-not-configured");
    Options::default()
        .with_open_requests(true)
        .with_home(home.clone())
        .with_system_root(cli.dir.path().join("sistema"))
        .with_key_source(KeyFile::new(cli.key_file()))
        // No test reads the real machine: without the sample file, the monitor measures nothing.
        .with_machine_sampler(FileSampler::new(cli.machine_sample()))
        .with_agent_environment([
            ("PATH", std::ffi::OsString::from("/usr/bin:/bin")),
            ("HOME", home.into_os_string()),
        ])
        .with_env(move |name| match name {
            "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            "TRAMA_CLAUDE_ACP_EXECUTABLE" => Some(no_agent.display().to_string()),
            _ => None,
        })
}

/// A socket left by an app that died: the file is there, and nobody listens on it.
pub fn orphan_socket(instance: &Path) {
    std::fs::create_dir_all(instance).unwrap();
    let socket = Instance::at(instance).socket();
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(socket.exists());
}
