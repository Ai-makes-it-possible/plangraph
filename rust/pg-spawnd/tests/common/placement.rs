use crate::common::{ChildGuard, McpClient, TempDir};
use serde_json::{json, Value};

/// Give a fixture daemon only what the fixture supplies. Nothing of the caller's environment
/// reaches it: no policy or fleet override, no configuration under the real home, and no
/// installed reviewer CLI, whose names resolve to stubs that fail. Its inventory is the one
/// under `root/config`. Call this before setting the fixture's own variables.
pub fn isolate(command: &mut std::process::Command, root: &std::path::Path) {
    let [home, tools] = ["isolated-home", "isolated-tools"].map(|name| root.join(name));
    for directory in [&home, &tools] {
        std::fs::create_dir_all(directory).unwrap();
    }
    for reviewer in ["agy", "claude", "codex"] {
        pg_worker_core::executable_test_support::write_executable(
            tools.join(reviewer),
            "#!/bin/sh\nexit 99\n",
        );
    }
    command
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", tools.display()))
        .env("HOME", home)
        .env("PG_HOST_ROLES", "worker")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("isolated-state"));
}
pub struct Fixture {
    pub state: TempDir,
    _guard: ChildGuard,
    client: McpClient,
}
impl Fixture {
    pub fn new(command: &str, stdin: Value, extra: &[&str]) -> Self {
        Self::configured(command, stdin, extra, false, "launch", &[])
    }
    /// A server whose environment also holds `env`.
    #[allow(dead_code)]
    pub fn with_env(env: &[(&str, &std::path::Path)]) -> Self {
        Self::configured("exit 1", json!("review"), &[], false, "launch", env)
    }
    #[allow(dead_code)]
    pub fn with_launch_scratch(command: &str, stdin: Value, extra: &[&str]) -> Self {
        Self::configured(command, stdin, extra, false, "launch-adapter", &[])
    }
    #[allow(dead_code)]
    pub fn missing_launch() -> Self {
        Self::configured("", Value::Null, &[], true, "launch", &[])
    }
    /// A fixture whose own host inventory is the installed policy `policy`.
    #[allow(dead_code)]
    pub fn with_host_policy(policy: &Value) -> Self {
        Self::launched(
            "exit 0",
            Value::Null,
            &[],
            false,
            "launch",
            &[],
            Some(policy),
        )
    }
    fn configured(
        command: &str,
        stdin: Value,
        extra: &[&str],
        missing: bool,
        launcher: &str,
        env: &[(&str, &std::path::Path)],
    ) -> Self {
        Self::launched(command, stdin, extra, missing, launcher, env, None)
    }
    fn launched(
        command: &str,
        stdin: Value,
        extra: &[&str],
        missing: bool,
        launcher: &str,
        env: &[(&str, &std::path::Path)],
        policy: Option<&Value>,
    ) -> Self {
        let state = TempDir::new();
        let route = state.path().join("route");
        let launch = state.path().join(launcher);
        let plan =
            json!({"legs":[],"first_leg":{"id":"leg","harness":"h","model":"m","family":"f"}});
        let secret = ["private", "-", "credential"].concat();
        let stdin = stdin.as_str().unwrap_or("fixture prompt");
        let spec = json!({"argv":["/bin/sh","-c",command],"cwd":state.path(),"env":{"API_TOKEN":secret},"prompt":stdin,"stdin":stdin,"warnings":["warning"],"events":[{"event":"adapter"}]});
        for (path, body) in [
            (&route, format!("printf '%s' '{plan}'")),
            (
                &launch,
                format!(
                    "cat > '{}/request'\nprintf '%s' '{spec}'",
                    state.path().display()
                ),
            ),
        ] {
            pg_worker_core::executable_test_support::write_executable(
                path,
                format!("#!/bin/sh\n{body}\n"),
            );
        }
        let socket = state.path().join("socket");
        let mut cmd = std::process::Command::new(crate::binary::spawnd());
        isolate(&mut cmd, state.path());
        cmd.args(["serve", "--no-scope", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(state.path())
            .args(extra)
            .envs(env.iter().copied())
            // Keep dispatch non-blocking probes valid even on a multi-thread runtime.
            .env("TOKIO_WORKER_THREADS", "1")
            .env("PG_SPAWND_ADAPTER", route)
            .env("PG_SPAWND_LAUNCH_CMD", launch);
        if let Some(policy) = policy {
            let path = pg_worker_core::host_policy_copy::under(&state.path().join("config"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, policy.to_string()).unwrap();
        }
        if missing {
            cmd.env_remove("PG_SPAWND_LAUNCH_CMD")
                .env("PG_SPAWND_PYTHON", state.path().join("missing"));
        }
        let child = cmd.spawn().unwrap();
        let guard = ChildGuard { child };
        let mut client = McpClient::connect(&socket);
        client.initialize();
        Self {
            state,
            _guard: guard,
            client,
        }
    }
    pub fn call(&mut self, verb: &str, args: Value) -> Value {
        self.client.request(
            "tools/call",
            json!({"name":format!("plangraph_agent_{verb}"),"arguments":args}),
        )
    }
    pub fn spawn(&mut self, wait: f64) -> Value {
        self.call(
            "spawn",
            json!({"prompt":"verbatim\nprompt","card":{"x":1},"wait_seconds":wait,"verbose":true}),
        )
    }
}
pub fn payload(reply: Value) -> Value {
    serde_json::from_str(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}")),
    )
    .unwrap()
}
