use super::*;
use crate::executable_test_support::{write_executable, write_script};
use std::os::unix::fs::symlink;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn cache_in(parent: &Path, key: &[u8]) -> Cache {
    let target = parent.join("target");
    fs::create_dir_all(&target).unwrap();
    Cache::beside(&target, COMMIT, Some(key)).unwrap()
}

fn built(parent: &Path, content: &[u8]) -> PathBuf {
    let path = parent.join("built");
    write_executable(&path, content);
    path
}

fn bytes(cache: &Cache) -> Option<Vec<u8>> {
    cache
        .take("tool", None)
        .map(|program| fs::read(&program).unwrap())
}

fn private_folder(path: &Path) {
    crate::run::record_io::create_private_dir(path).unwrap();
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_kept_program_comes_back_under_the_same_key_only() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    assert_eq!(bytes(&cache), None);
    cache.keep("tool", &built(parent.path(), b"program"));
    assert_eq!(bytes(&cache).as_deref(), Some(&b"program"[..]));
    assert_eq!(bytes(&cache_in(parent.path(), b"two")), None);
    let mut unnamed = cache_in(parent.path(), b"one");
    unnamed.key = None;
    assert_eq!(bytes(&unnamed), None);
    unnamed.keep("tool", &built(parent.path(), b"other"));
    assert_eq!(bytes(&cache).as_deref(), Some(&b"program"[..]));
}

#[test]
fn an_entry_is_one_folder_of_three_files_and_no_temporary_folder_stays() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"program"));
    let root = parent.path().join(FOLDER);
    let entries: Vec<String> = names(&root)
        .into_iter()
        .filter(|name| name != ".lock")
        .collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(is_entry_name(&entries[0]), "{entries:?}");
    assert_eq!(names(&root.join(&entries[0])), ["digest", "key", "tool"]);
}

#[test]
fn the_loser_of_two_writers_keeps_the_first_entry_and_drops_its_own() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"first"));
    cache.keep("tool", &built(parent.path(), b"second"));
    assert_eq!(bytes(&cache).as_deref(), Some(&b"first"[..]));
    let left: Vec<String> = names(&parent.path().join(FOLDER))
        .into_iter()
        .filter(|name| name != ".lock")
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn a_publication_waits_for_the_lock_of_replacements() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"first"));
    let entry = cache.entry("tool").unwrap();
    fs::write(entry.join("tool"), b"changed").unwrap();
    // A writer that holds the lock has found the entry invalid and not yet removed it.
    let lock = cache.lock().unwrap();
    let second = parent.path().join("second");
    write_executable(&second, b"second");
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| cache.keep("tool", &second));
        std::thread::sleep(Duration::from_millis(300));
        // The entry it would replace is still the invalid one: nothing was renamed or removed.
        let observed = fs::read(entry.join("tool")).unwrap();
        // The lock is released before anything is asserted, so a failure cannot hang the writer.
        drop(lock);
        writer.join().unwrap();
        assert_eq!(observed, b"changed");
    });
    assert_eq!(bytes(&cache).as_deref(), Some(&b"second"[..]));
}

#[test]
fn pruning_waits_for_the_lock_of_replacements() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"program"));
    let lock = cache.lock().unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            cache.prune();
            done.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!done.load(std::sync::atomic::Ordering::SeqCst));
        drop(lock);
    });
    assert!(done.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn a_broken_entry_is_no_entry_and_the_next_build_replaces_it() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"program"));
    let entry = cache.entry("tool").unwrap();
    fs::write(entry.join("tool"), b"changed").unwrap();
    assert_eq!(bytes(&cache), None);
    cache.keep("tool", &built(parent.path(), b"program"));
    assert_eq!(bytes(&cache).as_deref(), Some(&b"program"[..]));
    // An entry that names another key is not this one either.
    fs::write(entry.join("key"), "0\n").unwrap();
    assert_eq!(bytes(&cache), None);
}

#[test]
fn a_linked_cache_folder_is_neither_read_nor_built_in() {
    let parent = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    symlink(elsewhere.path(), parent.path().join(FOLDER)).unwrap();
    assert!(cache.build_dir().is_none());
    cache.keep("tool", &built(parent.path(), b"program"));
    assert!(names(elsewhere.path()).is_empty());
    assert_eq!(bytes(&cache), None);
}

#[test]
fn a_build_folder_is_private_inside_the_cache_folder_and_ends_with_the_build() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    let folder = cache.build_dir().unwrap();
    let meta = fs::symlink_metadata(folder.path()).unwrap();
    assert!(own_folder(&meta));
    assert_eq!(folder.path().parent().unwrap(), parent.path().join(FOLDER));
    let path = folder.path().to_owned();
    drop(folder);
    assert!(!path.exists());
}

#[test]
fn the_number_the_age_and_the_leftovers_are_limited() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    private_folder(&cache.root);
    let mut made = Vec::new();
    for index in 0..KEEP + 2 {
        let name = format!("{index:040x}-0123456789abcdef-tool");
        made.push(cache.root.join(name));
    }
    let leftover = cache.root.join(".build-stale");
    let recent = cache.root.join(".build-recent");
    let unrelated = cache.root.join("unrelated");
    for folder in made.iter().chain([&leftover, &recent, &unrelated]) {
        private_folder(folder);
    }
    let long_ago = SystemTime::now() - Duration::from_secs(3 * 86_400);
    fs::File::open(&leftover)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    for (index, folder) in made.iter().enumerate() {
        let used = SystemTime::now() - Duration::from_secs(10 * (KEEP as u64 + 2 - index as u64));
        fs::File::open(folder).unwrap().set_modified(used).unwrap();
    }
    cache.keep("tool", &built(parent.path(), b"program"));
    let left = names(&cache.root);
    assert!(!left.contains(&".build-stale".to_owned()), "{left:?}");
    assert!(left.contains(&".build-recent".to_owned()), "{left:?}");
    assert!(left.contains(&"unrelated".to_owned()), "{left:?}");
    let entries = left.iter().filter(|name| is_entry_name(name)).count();
    assert_eq!(entries, KEEP, "{left:?}");
}

/// A cargo and a rustc that print the version the test sets in the command's environment.
struct Toolchain {
    cargo: PathBuf,
    rustc: PathBuf,
}

fn toolchain(folder: &Path) -> Toolchain {
    Toolchain {
        cargo: write_script(
            folder,
            "cargo",
            "#!/bin/sh\necho \"cargo $FIXTURE_CARGO\"\n",
        ),
        rustc: write_script(
            folder,
            "rustc",
            "#!/bin/sh\necho \"rustc $FIXTURE_RUSTC\"\n",
        ),
    }
}

fn command(tools: &Toolchain) -> Command {
    let mut command = Command::new(&tools.cargo);
    command
        .env("RUSTC", &tools.rustc)
        .env("FIXTURE_CARGO", "1.0")
        .env("FIXTURE_RUSTC", "2.0")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("CARGO_HOME", "/nonexistent-cargo-home");
    command
}

#[test]
fn the_key_holds_the_flags_the_compilers_and_every_config_file() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(root.join(".cargo")).unwrap();
    fs::write(root.join(".cargo/config.toml"), "[build]\njobs = 2\n").unwrap();
    let key = |cargo: &Command| key_of(cargo, &root).unwrap();
    let base = key(&command(&tools));
    assert_eq!(base, key(&command(&tools)));
    // The folders of the build differ on every build and are no part of the key.
    assert_eq!(base, key(&with(&tools, "CARGO_TARGET_DIR", "/a/b")));
    for (name, value) in [
        ("RUSTFLAGS", "-C target-cpu=native"),
        ("CARGO_BUILD_TARGET", "other"),
        ("FIXTURE_CARGO", "1.1"),
        ("FIXTURE_RUSTC", "2.1"),
    ] {
        assert_ne!(base, key(&with(&tools, name, value)), "{name}");
    }
    fs::write(root.join(".cargo/config.toml"), "[build]\njobs = 3\n").unwrap();
    assert_ne!(base, key(&command(&tools)));
    // A file the configuration includes counts too.
    fs::write(
        root.join(".cargo/config.toml"),
        "include = [\"more.toml\"]\n",
    )
    .unwrap();
    fs::write(root.join(".cargo/more.toml"), "[build]\njobs = 1\n").unwrap();
    let included = key(&command(&tools));
    fs::write(root.join(".cargo/more.toml"), "[build]\njobs = 2\n").unwrap();
    assert_ne!(included, key(&command(&tools)));
    // The configuration of the Cargo home applies too.
    let home = parent.path().join("home");
    fs::create_dir(&home).unwrap();
    let at_home = with(&tools, "CARGO_HOME", home.to_str().unwrap());
    let before = key(&at_home);
    fs::write(home.join("config.toml"), "[net]\nretry = 1\n").unwrap();
    assert_ne!(before, key(&at_home));
}

fn with(tools: &Toolchain, name: &str, value: &str) -> Command {
    let mut changed = command(tools);
    changed.env(name, value);
    changed
}

#[test]
fn a_committed_config_gives_the_same_key_in_every_fresh_checkout() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let keys: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|name| {
            let root = parent.path().join(name);
            fs::create_dir_all(root.join(".cargo")).unwrap();
            fs::write(
                root.join(".cargo/config.toml"),
                "include = [\"more.toml\"]\n",
            )
            .unwrap();
            fs::write(root.join(".cargo/more.toml"), "[build]\njobs = 2\n").unwrap();
            key_of(&command(&tools), &root).unwrap()
        })
        .collect();
    assert_eq!(keys[0], keys[1]);
}

#[test]
fn the_compiler_cargo_selects_is_the_one_probed_or_there_is_no_key() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(root.join(".cargo")).unwrap();
    let by_setting = |version: &str| {
        let mut cargo = command(&tools);
        cargo
            .env_remove("RUSTC")
            .env("CARGO_BUILD_RUSTC", &tools.rustc)
            .env("FIXTURE_RUSTC", version);
        key_of(&cargo, &root).unwrap()
    };
    assert_ne!(by_setting("2.0"), by_setting("2.1"));
    fs::write(
        root.join(".cargo/config.toml"),
        "[build]\nrustc = \"other\"\n",
    )
    .unwrap();
    assert!(key_of(&command(&tools), &root).is_none());
}

#[test]
fn overlapping_writers_of_an_invalid_entry_leave_one_valid_entry() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"first"));
    fs::write(cache.entry("tool").unwrap().join("tool"), b"changed").unwrap();
    let contents: Vec<Vec<u8>> = (0..6).map(|n| format!("writer {n}").into_bytes()).collect();
    let start = std::sync::Barrier::new(contents.len());
    std::thread::scope(|scope| {
        for (index, content) in contents.iter().enumerate() {
            let (cache, start) = (&cache, &start);
            let source = parent.path().join(format!("built-{index}"));
            write_executable(&source, content);
            scope.spawn(move || {
                start.wait();
                cache.keep("tool", &source);
            });
        }
    });
    let kept = bytes(&cache).expect("a valid entry");
    assert!(contents.contains(&kept), "{kept:?}");
    let left: Vec<String> = names(&cache.root)
        .into_iter()
        .filter(|name| name != ".lock")
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn a_wrapper_replaced_in_place_changes_the_key_and_a_missing_one_gives_none() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(&root).unwrap();
    let wrapper = parent.path().join("wrapper");
    write_executable(&wrapper, "#!/bin/sh\nexec \"$@\"\n");
    let key = || {
        key_of(
            &with(&tools, "RUSTC_WRAPPER", wrapper.to_str().unwrap()),
            &root,
        )
    };
    let before = key().unwrap();
    write_executable(&wrapper, "#!/bin/sh\nexec \"$@\" # changed\n");
    assert_ne!(before, key().unwrap());
    assert!(key_of(
        &with(&tools, "RUSTC_WRAPPER", "/nonexistent/wrapper"),
        &root
    )
    .is_none());
}

#[test]
fn a_wrapper_named_by_a_config_is_taken_from_the_folder_above_the_config() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(root.join(".cargo")).unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::write(
        root.join(".cargo/config.toml"),
        "[build]\nrustc-wrapper = \"bin/wrap\"\n",
    )
    .unwrap();
    write_executable(root.join("bin/wrap"), "#!/bin/sh\nexec \"$@\"\n");
    let before = key_of(&command(&tools), &root).unwrap();
    write_executable(root.join("bin/wrap"), "#!/bin/sh\nexec \"$@\" # changed\n");
    assert_ne!(before, key_of(&command(&tools), &root).unwrap());
    fs::remove_file(root.join("bin/wrap")).unwrap();
    assert!(key_of(&command(&tools), &root).is_none());
}

#[test]
fn a_relative_path_entry_is_searched_from_the_checkout() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(root.join("bin")).unwrap();
    write_executable(root.join("bin/wrap"), "#!/bin/sh\nexec \"$@\"\n");
    let key = || {
        let mut changed = with(&tools, "RUSTC_WRAPPER", "wrap");
        changed.env("PATH", "bin");
        key_of(&changed, &root)
    };
    let before = key().unwrap();
    write_executable(root.join("bin/wrap"), "#!/bin/sh\nexec \"$@\" # changed\n");
    assert_ne!(before, key().unwrap());
}

#[test]
fn a_relative_cargo_home_is_read_from_the_checkout() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(root.join("home")).unwrap();
    let key = || key_of(&with(&tools, "CARGO_HOME", "home"), &root).unwrap();
    let before = key();
    fs::write(root.join("home/config.toml"), "[net]\nretry = 1\n").unwrap();
    assert_ne!(before, key());
}

#[test]
fn a_program_without_the_execute_bit_is_no_entry() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    cache.keep("tool", &built(parent.path(), b"program"));
    assert!(bytes(&cache).is_some());
    let plain = parent.path().join("plain");
    fs::write(&plain, b"x").unwrap();
    let mode = fs::metadata(&plain).unwrap().permissions();
    fs::set_permissions(cache.entry("tool").unwrap().join("tool"), mode).unwrap();
    assert_eq!(bytes(&cache), None);
    cache.keep("tool", &built(parent.path(), b"program"));
    assert!(bytes(&cache).is_some());
}

#[test]
fn writers_that_meet_a_missing_cache_folder_all_use_the_one_made() {
    let parent = tempfile::tempdir().unwrap();
    let cache = cache_in(parent.path(), b"one");
    let start = std::sync::Barrier::new(8);
    let made: Vec<bool> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    cache.build_dir().is_some()
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    assert!(made.iter().all(|made| *made), "{made:?}");
}

#[test]
fn what_cannot_be_read_gives_no_key() {
    let parent = tempfile::tempdir().unwrap();
    let tools = toolchain(parent.path());
    let root = parent.path().join("checkout");
    fs::create_dir_all(root.join(".cargo")).unwrap();
    assert!(key_of(&command(&tools), &root).is_some());
    // A compiler that does not answer.
    assert!(key_of(&with(&tools, "RUSTC", "/nonexistent/rustc"), &root).is_none());
    // A Cargo that does not answer.
    assert!(key_of(&Command::new("/nonexistent/cargo"), &root).is_none());
    // A configuration file that cannot be read, and one that is not a configuration.
    fs::create_dir(root.join(".cargo/config.toml")).unwrap();
    assert!(key_of(&command(&tools), &root).is_none());
    fs::remove_dir(root.join(".cargo/config.toml")).unwrap();
    fs::write(root.join(".cargo/config.toml"), "[build\n").unwrap();
    assert!(key_of(&command(&tools), &root).is_none());
}
