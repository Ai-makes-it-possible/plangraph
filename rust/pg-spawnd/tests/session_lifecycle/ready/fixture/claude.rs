use serde_json::Value;

pub(super) struct Script<'a> {
    pub case: &'a str,
    pub projects: &'a str,
    pub peer: &'a str,
    pub next: &'a str,
    pub successor: &'a str,
    pub started: &'a str,
    pub second: &'a str,
    pub outgoing: &'a Value,
    pub old: &'a Value,
    pub busy: &'a Value,
    pub blocker: &'a Value,
    pub unrelated: &'a Value,
    pub stale_ms: u64,
}

impl Script<'_> {
    pub(super) fn render(&self) -> String {
        let Self {
            case,
            projects,
            peer,
            next,
            successor,
            started,
            second,
            outgoing,
            old,
            busy,
            blocker,
            unrelated,
            stale_ms,
        } = self;
        format!(
            r#"#!/bin/sh
case "$1" in
agents)
  case "{case}" in
  child-busy|child-unknown|retry-baseline|retry-child-busy|retry-union|unreadable-daemon|lost-child|late-activity|late-row|late-new-transcript|late-link|late-vanished|late-stop)
    for record in spawn-state/runs/*/record.json; do
      if [ -f "$record" ]; then
        case "{case}" in
        child-busy|child-unknown) : > busy ;;
        unreadable-daemon) /bin/mkdir -p .claude/daemon/roster.json; : > busy ;;
        late-activity)
          if [ -f registered ]; then printf 'working\n' >> '{projects}/{peer}.jsonl'; fi
          : > registered ;;
        late-row)
          if [ -f scanned ]; then : > busy; fi
          if [ -f registered ]; then : > scanned; fi
          : > registered ;;
        late-new-transcript|late-link|late-vanished|late-stop)
          if [ -f scanned ]; then
            case "{case}" in
            late-new-transcript)
              /bin/mkdir -p .claude/projects/new-worktree
              printf 'working\n' > '.claude/projects/new-worktree/{peer}.jsonl' ;;
            late-link)
              if [ -f new-link.json ]; then /bin/mv new-link.json .claude/jobs/fixture-job/state.json; fi ;;
            late-vanished) : > vanished ;;
            late-stop)
              /bin/mkdir -p .local/state/routing/stopped-roles
              printf '{{}}\n' > .local/state/routing/stopped-roles/build.json ;;
            esac
          fi
          if [ -f registered ]; then : > scanned; fi
          : > registered ;;
        *) : > registered ;;
        esac
      fi
    done
    ;;
  esac
  printf '['
  separator=
  if [ ! -f stopped ]; then printf '%s' '{outgoing}'; separator=,; fi
  show_peer=true
  case "{case}" in
  bad-card-alone|remote-alone) show_peer=false ;;
  late-vanished) if [ -f vanished ]; then show_peer=false; fi ;;
  retry-baseline|retry-child-busy|lost-child) if [ ! -f registered ]; then show_peer=false; fi ;;
  retry-union) if [ -f registered ] && [ ! -f launched ]; then show_peer=false; fi ;;
  esac
  if "$show_peer"; then
    printf '%s' "$separator"
    if [ -f busy ]; then printf '%s' '{busy}'; else printf '%s' '{old}'; fi
    separator=,
  fi
  if [ -f blocker ]; then printf '%s%s' "$separator" '{blocker}'; separator=,; fi
  case "{case}" in
  unrelated-successor|bound-ack|stale-job-*) printf '%s%s' "$separator" '{unrelated}'; separator=, ;;
  identity-baseline) if [ ! -f started ]; then printf '%s%s' "$separator" '{unrelated}'; separator=,; fi ;;
  parent-baseline)
    if [ ! -d spawn-state/runs ]; then : > parent-saw; printf '%s%s' "$separator" '{unrelated}'; separator=,; fi ;;
  esac
  if [ -f started ]; then
    IFS= read -r launched_row < started
    printf '%s%s' "$separator" "$launched_row"
    if [ "{case}" = identity-ambiguous ]; then
      IFS= read -r start_ms < start-ms
      printf ',%s,"startedAt":%s}}' '{second}' "$start_ms"
    fi
  fi
  printf ']\n' ;;
--bg)
  first=false
  if [ ! -f launched ]; then first=true; fi
  printf '%s\n' "$@" >> launched
  if [ "{case}" = baseline-successor ]; then printf '%s\n' '{peer}'; exit 0; fi
  if [ "{case}" = unrelated-successor ]; then printf '%s\n' '44444444-4444-4444-4444-444444444444'; exit 0; fi
  if [ "{case}" = lost-child ] && [ "$first" = true ]; then : > busy; kill -KILL "$PPID"; exit 3; fi
  if [ "{case}" = retry-busy ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-child-busy ] && [ "$first" = true ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-baseline ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = retry-union ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = stable-pair ]; then
    printf 'replacement' > snapshot.md
    printf 'replacement' > snapshot.card.md
  fi
  start_ms=$(/bin/date +%s%3N)
  if [ "{case}" = identity-stale ]; then start_ms={stale_ms}; fi
  printf '%s\n' "$start_ms" > start-ms
  if [ "{case}" = reserved-launch-name ]; then
    while [ "$#" -gt 1 ] && [ "$1" != -n ]; do shift; done
    requested=$2
    printf '%s\n' "$requested" > requested-name
    printf '%s,"name":"%s","startedAt":%s}}\n' '{started}' "$requested" "$start_ms" > started
  else
    printf '%s,"startedAt":%s}}\n' '{started}' "$start_ms" > started
  fi
  printf '%s\n' '{{"type":"assistant"}}' > '{projects}/{successor}.jsonl'
  case "{case}" in
  bound-ack) printf '%s\n' 'Backgrounded (33333333)' 'diagnostic 44444444-4444-4444-4444-444444444444' ;;
  stale-job-*) printf '%s\n' 'backgrounded 33333333' ;;
  labeled-successor|identity-other-checkout) printf 'Session ID: %s\n' '{next}' ;;
  identity-mixed) printf 'Session ID: %s\nSession ID: %s\n' '{next}' '44444444-4444-4444-4444-444444444444' ;;
  identity-mixed-job) printf 'backgrounded 33333333\nSession ID: %s\n' '44444444-4444-4444-4444-444444444444' ;;
  identity-wrong-job) printf '%s\n' 'backgrounded 99999999' ;;
  identity-current-failure)
    /bin/mkdir -p .claude/jobs/33333333
    printf '{{"state":"failed","sessionId":"%s","detail":"fixture startup failed"}}\n' '{next}' > .claude/jobs/33333333/state.json
    printf '%s\n' 'backgrounded 33333333' ;;
  identity-diagnostic) printf '%s\n' 'diagnostic 44444444-4444-4444-4444-444444444444' ;;
  roster-successor|identity-*) printf '%s\n' 'backgrounded no-id' ;;
  *) printf '%s\n' '{successor}' ;;
  esac ;;
stop) printf '%s\n' "$2" >> stopped ;;
esac
"#
        )
    }
}
