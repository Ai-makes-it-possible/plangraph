//! Local CLI transport doubles for feeder integration tests.

pub(crate) mod checkout;
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

pub const CONFIG: &str = ".config/plangraph";
pub const MARKER: &str = ".config/plangraph/feeder.off";
pub const STATE: &str = ".local/state/plangraph/feeder";
pub const RECEIPT: &str = ".local/state/plangraph/feeder/launch-old/receipt.json";
pub const JOURNAL: &str = ".local/state/plangraph/feeder/events.jsonl";
pub const FIXED_FACTS: &[&str] = &["--facts", "facts.json"];

pub struct Feeder {
    service: Option<std::process::Child>,
    home: tempfile::TempDir,
    now: i64,
    host: &'static str,
}

impl Drop for Feeder {
    /// Reap the process that provides the fixture's systemd service settings.
    fn drop(&mut self) {
        if let Some(service) = &mut self.service {
            let _ = service.kill();
            let _ = service.wait();
        }
    }
}

impl Feeder {
    pub fn new(host: &'static str) -> Self {
        let f = Self {
            service: None,
            home: checkout::checkout_with_cards(&[
                ("AAA-1", "src/one.rs"),
                ("AAA-2", "src/two.rs"),
                ("BBB-1", "src/three.rs"),
            ]),
            now: chrono::Utc::now().timestamp(),
            host,
        };
        for dir in [CONFIG, STATE] {
            fs::create_dir_all(f.at(dir)).unwrap();
        }
        f.write("token", "fixture-token");
        f.write("claim-token", "fixture-claim-token");
        f.write("fixture.env", "");
        f.write("rules.md", "fixture rules");
        f.write(
            "policy.toml",
            format!(
                "ram_per_run_bytes = 1\nram_floor_bytes = 0\nwindows_ram_floor_bytes = 0\n\
                 disk_floor_bytes = 1\ncpu_pressure_max_percent = 100\n[max_writers]\n{host} = 1\n",
            ),
        );
        f.write(
            "facts.json",
            json!({"host":host,"observed_at":f.now,"free_ram_bytes":16000000000u64,
                "free_disk_bytes":24000000000u64})
            .to_string(),
        );
        f.write("runs.json", r#"{"runs":[]}"#);
        f.write(
            "ready.json",
            r#"{"items":[{"key":"plangraph:AAA-1","state":"open","priority":20},{"key":"plangraph:AAA-2","state":"open","priority":10}]}"#,
        );
        f.write("held-other", "99\n");
        f.script(
            "curl",
            r#"
previous= data= verb= write_out=
for arg do
    if [ "$previous" = --data ]; then data=$arg; fi
    if [ "$previous" = --write-out ]; then write_out=$arg; fi
    case "$arg" in http://*/v1/*) verb=${arg##*/} ;; esac
    previous=$arg
done
# Two logins, as the Keeper sees them: the reading one sees every project and writes nothing,
# the claiming one is limited to its project.
auth=
IFS= read -r auth
case "$auth" in *fixture-claim-token*) login=claim ;; *) login=read ;; esac
if [ -f "$HOME/delay-${verb%%\?*}" ]; then /bin/sleep "$(/bin/cat "$HOME/delay-${verb%%\?*}")"; fi
[ "$write_out" = "$(printf '\n%%{http_code}\n%%{content_type}\n%%{size_download}')" ] || exit 1
if [ "$verb" = "$FIXTURE_SLOW_KEEPER_VERB" ] && [ -n "$verb" ]; then
    printf '%s\n' "$verb" > "$HOME/slow-keeper-started"
    exec /bin/sleep 8
fi
status=200 content_type=application/json
case "$verb" in
    ready\?*) if [ -f "$HOME/ready-status" ]; then status=$(/bin/cat "$HOME/ready-status"); fi ;;
esac
if [ "$status" = 204 ]; then
    printf '\n204\n\n0'
    exit 0
fi
reject() { printf '%s: %s %s\n' "$1" "$verb" "$data" >> "$HOME/unexpected"; exit 1; }
body=$(
case "$login:$verb" in
    read:claim\?* | read:release\?* | read:feeder_backoff\?*)
        reject 'the Keeper refuses a login without the project' ;;
    claim:attempts\?*) reject 'the history of one project only' ;;
esac
case "$verb" in
    ready\?*) /bin/cat "$HOME/ready.json" ;;
    attempts\?*) if [ -f "$HOME/attempts.json" ]; then /bin/cat "$HOME/attempts.json"; else printf '[]'; fi ;;
    snapshot\?*)
        if [ -f "$HOME/snapshot.json" ]; then
            /bin/cat "$HOME/snapshot.json"
        else
            printf '{"items":['
            comma=
            for epoch in 11 22; do
                if [ -f "$HOME/held-$epoch" ]; then state=claimed; else state=open; fi
                key=${epoch%?}
                # The priorities of the fixture's ready list.
                if [ "$epoch" = 11 ]; then priority=20; else priority=10; fi
                printf '%s{"key":"plangraph:AAA-%s","state":"%s","epoch":%s,"priority":%s}' "$comma" "$key" "$state" "$epoch" "$priority"
                comma=,
            done
            printf ']}'
        fi ;;
    show\?*) if [ -f "$HOME/show-${verb##*key=}" ]; then /bin/cat "$HOME/show-${verb##*key=}"
        else
            case "${verb##*key=}" in *BBB-1) epoch=33 ;; *AAA-2) epoch=22 ;; *) epoch=11 ;; esac
            if [ -f "$HOME/held-$epoch" ]; then state=claimed; else state=open; fi
            printf '{"key":"%s","state":"%s","epoch":%s,"evidence":[],"work_exists":{"commits":[],"lanes":[]}}' "${verb##*key=}" "$state" "$epoch"
        fi ;;
    whoami\?*)
        if [ "$login" = claim ]; then
            if [ -f "$HOME/whoami-claim.json" ]; then /bin/cat "$HOME/whoami-claim.json"; else printf '{"name":"fixture","role":"worker","projects":["plangraph"]}'; fi
        elif [ -f "$HOME/whoami.json" ]; then /bin/cat "$HOME/whoami.json"
        else printf '{"name":"fixture","role":"worker","projects":[]}'; fi ;;
    claim\?*)
        printf '%s\n' "$data" >> "$HOME/claims"
        if [ -f "$HOME/off-on-claim" ]; then : > "$HOME/.config/plangraph/feeder.off"; fi
        if [ -f "$HOME/policy-on-claim" ]; then /bin/cp "$HOME/policy-on-claim" "$HOME/deploy/feeder/policy.toml"; fi
        case "$data" in
            '{"key":"plangraph:AAA-1"}') epoch=11 ;;
            '{"key":"plangraph:AAA-2"}') epoch=22 ;;
            '{"key":"plangraph:BBB-1"}') [ -f "$HOME/claim-bbb" ] || exit 1; epoch=33 ;;
            *) exit 1 ;;
        esac
        printf '%s\n' "$epoch" > "$HOME/held-$epoch"
        # The Keeper lists a claimed item as ready no longer.
        if [ -f "$HOME/ready-after-claim-$epoch" ]; then /bin/cp "$HOME/ready-after-claim-$epoch" "$HOME/ready.json"; fi
        if [ -f "$HOME/snapshot-after-claim-$epoch" ]; then /bin/cp "$HOME/snapshot-after-claim-$epoch" "$HOME/snapshot.json"; fi
        printf '{"epoch":%s}' "$epoch" ;;
    release\?*)
        printf '%s\n' "$data" >> "$HOME/releases"
        if [ -f "$HOME/release-down" ]; then exit 1; fi
        case "$data" in
            '{"epoch":11,"key":"plangraph:AAA-1"}'|'{"key":"plangraph:AAA-1","epoch":11}') epoch=11 ;;
            '{"epoch":22,"key":"plangraph:AAA-2"}'|'{"key":"plangraph:AAA-2","epoch":22}') epoch=22 ;;
            '{"epoch":33,"key":"plangraph:BBB-1"}'|'{"key":"plangraph:BBB-1","epoch":33}') epoch=33 ;;
            '{"epoch":41,"key":"plangraph:OLD-1"}'|'{"key":"plangraph:OLD-1","epoch":41}') epoch=41 ;;
            *) exit 1 ;;
        esac
        IFS= read -r current < "$HOME/held-$epoch" || exit 1
        [ "$current" = "$epoch" ] || exit 1
        /bin/rm "$HOME/held-$epoch" || exit 1
        if [ -f "$HOME/inventory-after-release-$epoch" ]; then
            /bin/cp "$HOME/inventory-after-release-$epoch" "$HOME/ready.json"
            /bin/cp "$HOME/inventory-after-release-$epoch" "$HOME/snapshot.json"
        fi
        printf '{}' ;;
    feeder_backoff\?*)
        if [ -z "$data" ]; then
            if [ -f "$HOME/backoff-down" ]; then exit 1; fi
            if [ -f "$HOME/backoff.json" ]; then /bin/cat "$HOME/backoff.json"
            else printf '{"limits":{},"items":{}}'; fi
        else
            printf '%s\n' "$data" >> "$HOME/backoff-writes"
            attempt=${data#*'"attempt":"'}
            [ "$attempt" != "$data" ] || reject 'no attempt'
            attempt=${attempt%%'"'*}
            reserved=
            if [ -f "$HOME/reserved" ]; then
                while read -r id roster; do
                    [ "$id" = "$attempt" ] && reserved=$roster
                done < "$HOME/reserved"
            fi
            case "$data" in
                *'"op":"settle"'*)
                    key=${data#*'"key":"'}
                    key=${key%%'"'*}
                    case "$key" in
                        plangraph:AAA-1) member=1 ;;
                        plangraph:AAA-2) member=2 ;;
                        plangraph:BBB-1) member=3 ;;
                        *) reject 'unknown member' ;;
                    esac
                    case "$reserved" in
                        *"$member"*) printf '{"settled":true}' ;;
                        *) reject 'no reservation' ;;
                    esac ;;
                *'"op":"reserve"'* | *'"op":"dispatch"'*)
                    members=${data#*'"members":['}
                    members=${members%%']'*}
                    one='{"epoch":11,"key":"plangraph:AAA-1"}' two='{"epoch":22,"key":"plangraph:AAA-2"}'
                    uno='{"key":"plangraph:AAA-1","epoch":11}' dos='{"key":"plangraph:AAA-2","epoch":22}'
                    # The Keeper reads a map, so member and field order do not matter.
                    rest=$members roster=
                    three='{"epoch":33,"key":"plangraph:BBB-1"}' tres='{"key":"plangraph:BBB-1","epoch":33}'
                    for pair in "$one" "$uno" "$two" "$dos" "$three" "$tres"; do
                        case "$rest" in *"$pair"*) ;; *) continue ;; esac
                        case "$pair" in *AAA-1*) roster=1$roster ;; *BBB-1*) roster=${roster}3 ;; *) roster=${roster}2 ;; esac
                        rest=${rest%%"$pair"*}${rest#*"$pair"}
                    done
                    case "$rest:$roster" in
                        :1|:2|:3|,:12) ;;
                        *) reject 'unknown member or epoch' ;;
                    esac
                    case "$roster" in *1*) [ -f "$HOME/held-11" ] || exit 1 ;; esac
                    case "$roster" in *2*) [ -f "$HOME/held-22" ] || exit 1 ;; esac
                    case "$roster" in *3*) [ -f "$HOME/held-33" ] || exit 1 ;; esac
                    case "$data" in
                        *'"op":"dispatch"'*)
                            [ "$reserved" = "$roster" ] || reject 'not the reservation'
                            if [ -f "$HOME/on-dispatch" ]; then . "$HOME/on-dispatch"; fi
                            digest=${data#*'"status":"'}
                            [ "$digest" != "$data" ] || reject 'no status digest'
                            digest=${digest%%'"'*}
                            [ "${#digest}" -eq 64 ] || reject 'no status digest'
                            case "$digest" in *[!0-9a-f]*) reject 'no status digest' ;; esac
                            printf '{"dispatch":true}' ;;
                        *)
                            printf '%s %s\n' "$attempt" "$roster" >> "$HOME/reserved"
                            if [ -f "$HOME/reserve-lost" ]; then exit 1; fi
                            printf '{"granted":true}' ;;
                    esac ;;
                *) reject 'unknown op' ;;
            esac
        fi ;;
    *) printf '%s\n' "$verb" >> "$HOME/unexpected"; exit 1 ;;
esac
) || exit 1
LC_ALL=C
printf '%s\n%s\n%s\n%s' "$body" "$status" "$content_type" "${#body}"
"#,
        );
        f.script(
            "python3",
            r#"
case "$*" in
    *'cli ps'*)
        # What a test changes while the writers of this computer are listed.
        if [ "$4" = --local ] && [ -f "$HOME/on-inventory" ]; then . "$HOME/on-inventory"; /bin/rm "$HOME/on-inventory"; fi
        # The real listing asks other computers over SSH.
        if [ -f "$HOME/remote-query" ]; then ssh -o BatchMode=yes -o ConnectTimeout=2 -- fixture "$(/bin/cat "$HOME/remote-query")" >/dev/null; fi
        # The real listing finishes abandoned runs through this program, when it can run it.
        if [ -n "$PLANGRAPH_LIFECYCLE_PUBLISHER" ]; then "$PLANGRAPH_LIFECYCLE_PUBLISHER" reconcile-supervisors 2>/dev/null; fi
        if [ -f "$HOME/spawns" ] && [ -f "$HOME/list-after-spawn" ]; then
            [ "$4" = --local ] || exit 1
            set -- "$HOME"/.local/share/plangraph/handoffs/plan-order/reviews/status-*/status.txt
            printf '{"runs":[{"role":"implement","run_id":"run-recovered","status":"running","item_key":"plangraph:AAA-1","item_keys":["plangraph:AAA-1","plangraph:AAA-2"],"writer_status_path":"%s"}]}' "$1"
        else
            /bin/cat "$HOME/runs.json"
        fi ;;
    *'cli spawn'*)
        if [ -f "$HOME/backoff-writes" ]; then /bin/cp "$HOME/backoff-writes" "$HOME/writes-at-spawn"; fi
        for arg do
            case "$arg" in @*) /bin/cp "${arg#@}" "$HOME/card-at-spawn" ;; esac
        done
        printf 'spawn\n' >> "$HOME/spawns"
        if [ -f "$HOME/on-spawn" ]; then . "$HOME/on-spawn"; fi
        printf '%s\n' "$FIXTURE_RECEIPT"
        exit 2 ;;
    *fetch_snapshot_rows*)
        left=80
        if [ -f "$HOME/quota-left" ]; then left=$(/bin/cat "$HOME/quota-left"); fi
        printf '[{"provider":"codex","window_key":"w","remaining_percentage":%s,"created_at":%s}]' "$left" "$FIXTURE_TIME" ;;
    *) printf '%s\n' "$*" >> "$HOME/unexpected"; exit 1 ;;
esac
"#,
        );
        f.script("powershell.exe", "printf '1048576\\n'");
        f
    }

    pub fn seed_terminal_no_commit(&self) -> String {
        fs::create_dir_all(self.at(RECEIPT).parent().unwrap()).unwrap();
        let original =
            json!({"run_id":"run-old","claim_epochs":{"plangraph:OLD-1":41}}).to_string();
        self.write(RECEIPT, &original);
        self.write("held-41", "41\n");
        self.write(
            "runs.json",
            r#"{"runs":[{"run_id":"run-old","role":"implement","status":"failed","ended":2.0,"exit_code":7,"reason":"no_commit: fixture"}]}"#,
        );
        original
    }

    pub fn at(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    pub fn write(&self, name: &str, body: impl AsRef<[u8]>) {
        fs::write(self.at(name), body).unwrap();
    }

    pub fn script(&self, name: &str, body: &str) {
        write_private_executable(
            self.at(&format!("bin/{name}")),
            format!("#!/bin/sh\n{body}"),
        );
    }

    /// Point the systemd probe at a live process with the fixture service's Keeper settings.
    #[allow(dead_code)] // Only named pick suites use the service login fixture.
    pub fn with_spawner_login(mut self, token_file: &str) -> Self {
        let service = Command::new("/bin/sleep")
            .arg("600")
            .env_clear()
            .env("PG_URL", "http://fixture.invalid")
            .env("PG_TOKEN_FILE", self.at(token_file))
            .spawn()
            .unwrap();
        self.script(
            "systemctl",
            &format!("printf 'LoadState=loaded\\nMainPID={}\\n'", service.id()),
        );
        self.service = Some(service);
        self
    }

    /// Use the CLI in its own crate. Other crates exercise the mechanical test entry.
    pub fn command(&self) -> Command {
        let program = std::env::var_os("NEXTEST_BIN_EXE_plangraph")
            .or_else(|| option_env!("CARGO_BIN_EXE_plangraph").map(Into::into))
            .expect("plangraph CLI test binary");
        self.command_for(&program)
    }

    /// Start a child with fixture-owned state and no inherited runtime configuration.
    pub(crate) fn command_for(&self, program: &std::ffi::OsStr) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.home.path())
            .env_clear()
            .env("HOME", self.home.path())
            .env("TMPDIR", self.home.path())
            .env("PATH", self.at("bin"))
            .env("WSL_INTEROP", "fixture")
            .env("PLANGRAPH_HOST_NAME", self.host)
            .env("PLANGRAPH_ENV_FILE", self.at("fixture.env"))
            .env(
                "PG_URL",
                fs::read_to_string(self.at("keeper-url"))
                    .unwrap_or_else(|_| "http://fixture.invalid".into()),
            )
            .env("PG_TOKEN_FILE", self.at("token"))
            .env("PG_FEEDER_TOKEN_FILE", self.at("claim-token"))
            .env("FIXTURE_TIME", self.now.to_string());
        command
    }

    pub fn feed_command(&self) -> Command {
        let mut command = self.command();
        command.args([
            "feed",
            "--once",
            "--policy",
            "policy.toml",
            "--house-rules",
            "rules.md",
        ]);
        command
    }

    pub fn feed(&self, receipt: &str, options: &[&str]) -> (i32, Value) {
        let mut command = if options
            .iter()
            .any(|arg| matches!(*arg, "--dry-run" | "--readback"))
        {
            let mut command = self.feed_command();
            command.args(options);
            command
        } else {
            self.mechanical_command(options)
        };
        let out = command.env("FIXTURE_RECEIPT", receipt).output().unwrap();
        assert!(!self.at("unexpected").exists());
        let row = tick_row(&out);
        (out.status.code().unwrap(), row)
    }

    /// Bypass the production dry gate only inside this integration test executable.
    pub fn mechanical_command(&self, options: &[&str]) -> Command {
        let args = [
            &[
                "--once",
                "--policy",
                "policy.toml",
                "--house-rules",
                "rules.md",
            ][..],
            options,
        ]
        .concat();
        let mut command = self.command_for(std::env::current_exe().unwrap().as_os_str());
        mechanical_args(&mut command, &args);
        command
    }

    pub fn rows(&self, name: &str) -> Vec<Value> {
        fs::read_to_string(self.at(name))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// Configure a test subprocess to execute one live-mechanics fixture.
pub fn mechanical_args(command: &mut Command, args: &[&str]) {
    command
        .args([
            "--exact",
            "feeder_safety_support::mechanical_entry",
            "--nocapture",
            "--quiet",
            "--test-threads=1",
        ])
        .env(
            "TEST_FEEDER_MECHANICAL_ARGS",
            serde_json::to_string(args).unwrap(),
        );
}

/// Decode the result row after any libtest framing.
pub fn tick_row(output: &std::process::Output) -> Value {
    let line = String::from_utf8_lossy(&output.stdout);
    let line = line
        .lines()
        .find(|line| line.starts_with('{'))
        .unwrap_or_else(|| panic!("{output:?}"));
    serde_json::from_str(line).unwrap()
}

#[test]
fn mechanical_entry() {
    let Ok(args) = std::env::var("TEST_FEEDER_MECHANICAL_ARGS") else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(&args).unwrap();
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let env_file = std::env::var_os("PLANGRAPH_ENV_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config/plangraph/plangraph.env"));
    let env = plangraph_cli::env::load(&env_file, std::env::vars()).unwrap();
    std::process::exit(plangraph_cli::feeder::run_mechanical_tick(
        &home, &env, &args,
    ));
}
