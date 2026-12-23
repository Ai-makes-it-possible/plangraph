//! Judge one `git push`: how it skips the checks and every branch it could write.
use super::{
    git::{dynamic, protected, Checkout, Effect, HOOKS_SKIP},
    judge, Judgement,
};

/// The options and operands of `git push` that decide what it does.
#[derive(Default)]
struct Push<'a> {
    no_verify: bool,
    dry_run: bool,
    delete: bool,
    every_branch: bool,
    tags: bool,
    hidden_option: bool,
    repository: Option<&'a str>,
    operands: Vec<&'a str>,
}

/// Whether `name` abbreviates `option` by at least `least` characters, as git accepts it.
fn abbreviates(name: &str, option: &str, least: usize) -> bool {
    name.len() >= least && option.starts_with(name)
}

/// Read the words after `git push` as git reads them.
fn parse(args: &[String]) -> Push<'_> {
    let mut push = Push::default();
    let mut words = args.iter().map(String::as_str);
    let mut options = true;
    while let Some(word) = words.next() {
        if !options || !word.starts_with('-') || word.len() == 1 {
            push.operands.push(word);
        } else if word == "--" {
            options = false;
        } else if word.starts_with("--") {
            let (name, value) = word
                .split_once('=')
                .map_or((word, None), |(name, value)| (name, Some(value)));
            push.hidden_option |= dynamic(name);
            if abbreviates(name, "--no-verify", 9) {
                push.no_verify = true;
            } else if abbreviates(name, "--verify", 5) {
                push.no_verify = false;
            } else if abbreviates(name, "--dry-run", 4) {
                push.dry_run = true;
            } else if abbreviates(name, "--delete", 5) {
                push.delete = true;
            } else if abbreviates(name, "--all", 4)
                || abbreviates(name, "--branches", 4)
                || abbreviates(name, "--mirror", 4)
            {
                push.every_branch = true;
            } else if name == "--tags" {
                push.tags = true;
            } else if name == "--repo" {
                push.repository = value.or_else(|| words.next());
            } else if value.is_none()
                && matches!(name, "--push-option" | "--receive-pack" | "--exec")
            {
                words.next();
            }
        } else {
            push.hidden_option |= dynamic(word) && !word.starts_with("-o");
            for (at, flag) in word.char_indices().skip(1) {
                push.dry_run |= flag == 'n';
                push.delete |= flag == 'd';
                if flag == 'o' {
                    if at + 1 == word.len() {
                        words.next();
                    }
                    break;
                }
            }
        }
    }
    push
}

/// Judge one push: find how it skips the checks, then every branch it could write.
pub(super) fn inspect(
    args: &[String],
    checkout: &Checkout,
    skip: Option<&'static str>,
    piped: bool,
) -> Effect {
    let push = parse(args);
    // Before a remote and a refspec, a variable stands where git reads options.
    let hidden = push.hidden_option
        || push.operands.len() > 2
            && dynamic(push.operands[0])
            && push.operands[1..].iter().any(|word| protected(word));
    let how = if push.no_verify {
        Some("--no-verify, which skips the checks")
    } else if push.dry_run {
        Some("-n/--dry-run, which is screened like a skip of the checks")
    } else if let Some(skip) = skip {
        Some(skip)
    } else if hidden {
        Some("an option the command does not spell out")
    } else {
        checkout.hooks_skipped().then_some(HOOKS_SKIP)
    };
    let Some(how) = how else {
        return Effect::None;
    };
    let destinations = if piped {
        Err("xargs adds operands the command does not show")
    } else {
        destinations(&push, checkout)
    };
    let refuse = |text: String| Effect::Refuse(format!("push-guard: refused (rule 3.55): {text}"));
    let destinations = match destinations {
        Ok(destinations) => destinations,
        Err(why) => {
            return refuse(format!(
                "this push uses {how}, and {why}. Name each branch in the command, or push \
                 without it; a branch of the merge queue is never pushed this way."
            ))
        }
    };
    let found = |wanted| destinations.iter().find(|name| judge(name) == wanted);
    if let Some(branch) = found(Judgement::Queue) {
        return refuse(format!(
            "the push to {branch} uses {how}. No grant can allow this: push without it, open a \
             pull request against main and let the merge queue check it."
        ));
    }
    if let Some(branch) = found(Judgement::Unproven) {
        return refuse(format!(
            "the push to {branch} uses {how}. No grant can be verified here, so ask routing; \
             the way to main is a pull request through the merge queue."
        ));
    }
    Effect::None
}

/// Every branch the push could write, or why that cannot be told.
fn destinations(push: &Push<'_>, checkout: &Checkout) -> Result<Vec<String>, &'static str> {
    if push.every_branch {
        return Err("it pushes every branch");
    }
    let remote = push.operands.first().copied().or(push.repository);
    let refspecs = push.operands.get(1..).unwrap_or_default();
    let mut found = Vec::new();
    if refspecs.is_empty() {
        if !push.tags {
            implicit(remote, checkout, &mut found)?;
        }
        return Ok(found);
    }
    let mut refspecs = refspecs.iter();
    while let Some(&spec) = refspecs.next() {
        if spec == "tag" {
            refspecs.next();
            continue;
        }
        refspec(spec, checkout, &mut found)?;
        // Without a destination, the configuration can send a branch elsewhere.
        if !spec.contains(':') && !push.delete {
            if checkout.config("push.default").as_deref() == Some("upstream") {
                found.extend(checkout.config(&format!("branch.{spec}.merge")));
            }
            if let Some(remote) = remote {
                configured(remote, checkout, &mut found)?;
            }
        }
    }
    Ok(found)
}

/// Add the destination of one refspec.
fn refspec(spec: &str, checkout: &Checkout, found: &mut Vec<String>) -> Result<(), &'static str> {
    if dynamic(spec) {
        return Err("a refspec is not spelled out");
    }
    let spec = spec.strip_prefix('+').unwrap_or(spec);
    let (destination, named) = spec
        .rsplit_once(':')
        .map_or((spec, false), |(_, destination)| (destination, true));
    if destination.is_empty() || destination.contains('*') && !destination.starts_with("refs/tags/")
    {
        return Err("a refspec covers more than one named branch");
    }
    if matches!(destination, "HEAD" | "@") {
        if named {
            return Err("a refspec writes the remote's default branch");
        }
        found.push(checkout.branch().ok_or("the current branch is unknown")?);
    } else {
        found.push(destination.to_owned());
    }
    Ok(())
}

/// Add the destinations of the push refspecs configured for `remote`.
fn configured(
    remote: &str,
    checkout: &Checkout,
    found: &mut Vec<String>,
) -> Result<bool, &'static str> {
    let key = format!("remote.{remote}.push");
    let specs = checkout
        .query(&["config", "--get-all", &key])
        .unwrap_or_default();
    for spec in specs.lines() {
        refspec(spec, checkout, found)?;
    }
    Ok(!specs.is_empty())
}

/// Add what a push without a refspec writes.
fn implicit(
    remote: Option<&str>,
    checkout: &Checkout,
    found: &mut Vec<String>,
) -> Result<(), &'static str> {
    let branch = checkout.branch().ok_or("the current branch is unknown")?;
    let remote = match remote {
        Some(remote) if dynamic(remote) => return Err("the remote is not spelled out"),
        Some(remote) => remote.to_owned(),
        None => checkout
            .config(&format!("branch.{branch}.pushRemote"))
            .or_else(|| checkout.config("remote.pushDefault"))
            .or_else(|| checkout.config(&format!("branch.{branch}.remote")))
            .unwrap_or_else(|| "origin".into()),
    };
    let mirror = checkout.query(&[
        "config",
        "--bool",
        "--get",
        &format!("remote.{remote}.mirror"),
    ]);
    if mirror.as_deref() == Some("true") {
        return Err("the remote mirrors every branch");
    }
    if configured(&remote, checkout, found)? {
        return Ok(());
    }
    match checkout.config("push.default").as_deref() {
        Some("matching") => return Err("push.default matches every branch"),
        Some("nothing") => {}
        Some("upstream" | "tracking") => {
            let upstream = checkout.config(&format!("branch.{branch}.merge"));
            found.push(upstream.unwrap_or(branch));
        }
        _ => found.push(branch),
    }
    Ok(())
}
