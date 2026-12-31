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
  if [ "${{FIXTURE_RUN_DIGEST-}}" = 1 ]; then : > digest-polled-agents; fi
  case "{case}" in
  child-busy|child-unknown|retry-baseline|retry-child-busy|retry-union|identity-retry-observed|unreadable-daemon|lost-child|late-activity|late-row|late-new-transcript|late-link|late-vanished|late-stop|closing-unmapped|closing-remapped-fallback)
    for record in spawn-state/runs/*/record.json; do
      if [ -f "$record" ]; then
        case "{case}" in
        child-busy|child-unknown) : > busy ;;
        retry-union)
          if [ ! -f peer-exited ]; then
            IFS= read -r pid < peer-pid
            kill "$pid"
            while [ ! -f peer-exited ]; do /bin/sleep .01; done
          fi
          : > registered ;;
        unreadable-daemon) /bin/mkdir -p .claude/daemon/roster.json; : > busy ;;
        late-activity)
          if [ -f registered ]; then printf 'working\n' >> '{projects}/{peer}.jsonl'; fi
          : > registered ;;
        late-row)
          if [ -f scanned ]; then : > busy; fi
          if [ -f registered ]; then : > scanned; fi
          : > registered ;;
        late-new-transcript|late-link|late-vanished|late-stop|closing-unmapped|closing-remapped-fallback)
          if [ -f scanned ]; then
            case "{case}" in
            late-new-transcript)
              /bin/mkdir -p .claude/projects/new-worktree
              printf 'working\n' > '.claude/projects/new-worktree/{peer}.jsonl' ;;
            late-link)
              if [ -f new-link.json ]; then /bin/mv new-link.json .claude/jobs/fixture-job/state.json; fi ;;
            late-vanished) : > vanished ;;
            closing-unmapped|closing-remapped-fallback)
              printf '{{"workers":{{}}}}\n' > .claude/daemon/roster.json
              : > worker-unmapped ;;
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
  parent-vanished) if [ -f child-entered ]; then show_peer=false; fi ;;
  retry-baseline|retry-child-busy|lost-child) if [ ! -f registered ]; then show_peer=false; fi ;;
  retry-union) if [ -f registered ] && [ ! -f launched ]; then show_peer=false; fi ;;
  esac
  if "$show_peer"; then
    printf '%s' "$separator"
    if [ "{case}" = retry-union ] && [ -f peer-exited ]; then
      /bin/cat peer-resumed.json
    elif [ -f busy ]; then printf '%s' '{busy}'; else printf '%s' '{old}'; fi
    separator=,
  fi
  if [ -f blocker ]; then printf '%s%s' "$separator" '{blocker}'; separator=,; fi
  case "{case}" in
  unrelated-successor|bound-ack|stale-job-*) printf '%s%s' "$separator" '{unrelated}'; separator=, ;;
  identity-baseline) if [ ! -f started ]; then printf '%s%s' "$separator" '{unrelated}'; separator=,; fi ;;
  parent-baseline)
    if [ ! -d spawn-state/runs ]; then : > parent-saw; printf '%s%s' "$separator" '{unrelated}'; separator=,; fi ;;
  identity-reservation-observed|identity-reservation-failed-setup)
    if [ -f child-entered ] && [ ! -f reserved-saw ]; then
      : > reserved-saw; printf '%s%s' "$separator" '{unrelated}'; separator=,
      if [ "{case}" = identity-reservation-failed-setup ]; then : > spawn-state; fi
    elif [ "{case}" = identity-reservation-failed-setup ] && [ -f spawn-state ]; then
      /bin/rm spawn-state
    fi ;;
  identity-retry-observed)
    if [ -f registered ] && [ ! -f launched ]; then
      : > first-child-saw; printf '%s%s' "$separator" '{unrelated}'; separator=,
    fi ;;
  large-binding) printf '%s' "$separator"; /bin/cat history.json; separator=, ;;
  esac
  show_started=true
  if [ "{case}" = identity-late-listed ] && [ -f start-ms ]; then
    IFS= read -r start_ms < start-ms
    elapsed=$(( $(/bin/date +%s%3N) - start_ms ))
    if [ "$elapsed" -lt 16000 ]; then show_started=false; fi
  fi
  if [ -f started ] && "$show_started"; then
    IFS= read -r launched_row < started
    printf '%s%s' "$separator" "$launched_row"
    if [ "{case}" = identity-ambiguous ]; then
      IFS= read -r start_ms < start-ms
      printf ',%s,"startedAt":%s}}' '{second}' "$start_ms"
    fi
  fi
  pending=.local/state/routing/launch/build.pending.json
  if [ -f "$pending" ]; then
    case "{case}" in
    promotion-missing) /bin/rm "$pending"; : > altered-pending ;;
    promotion-mismatch) printf '{{"session_id":"44444444-4444-4444-4444-444444444444"}}\n' > "$pending"; : > altered-pending ;;
    promotion-unwritable)
      if [ ! -f altered-pending ]; then
        /bin/mv .local/state/routing/launch/build.json original.json
        /bin/mkdir .local/state/routing/launch/build.json
        : > altered-pending
      fi ;;
    assistant-answers-later|linked-confirmation)
      if [ -f confirmation-sampled ]; then
        stamp=$(/bin/date -u +%Y-%m-%dT%H:%M:%S.%3NZ)
        printf '{{"type":"assistant","sessionId":"%s","timestamp":"%s","message":{{"content":"answer"}}}}\n' '{successor}' "$stamp" >> '{projects}/{successor}.jsonl'
        : > real-turn
      fi
      : > confirmation-sampled ;;
    linked-stale-answer|linked-wrong-session|linked-old-same-session)
      if [ ! -f real-turn ] && [ -f confirmation-sampled ]; then
        stamp=$(/bin/date -u +%Y-%m-%dT%H:%M:%S.%3NZ)
        printf '{{"type":"assistant","sessionId":"%s","timestamp":"%s","message":{{"content":"fresh answer"}}}}\n' '{next}' "$stamp" > fresh-answer.jsonl
        /bin/mv fresh-linked-job.json .claude/jobs/33333333/state.json
        : > real-turn
      fi
      : > confirmation-sampled ;;
    esac
  fi
  printf ']\n' ;;
--bg)
  first=false
  if [ ! -f launched ]; then first=true; fi
  printf '%s\n' "$@" >> launched
  if [ "{case}" = digest-at-spawn ]; then
    printf '%s\n' "${{PLANGRAPH_READY_DIGEST-}}" > digest-binding
    for record in .local/state/routing/launch/build.pending.json .local/state/routing/launch/sessions/build-*.json; do
      if [ -e "$record" ]; then : > digest-already-published; fi
    done
    /bin/cat .local/state/routing/launch/ready-*/build.card.md > digest-card-at-spawn || exit 3
  fi
  case "{case}" in digest-daemon*)
    for prompt do :; done
    command=$(printf '%s\n' "$prompt" | /bin/sed -n '1s/.*Run `\(.*\)` first.*/\1/p')
    printf '%s\n' "$command" > daemon-command
    for record in .local/state/routing/launch/build*.json .local/state/routing/launch/sessions/build-*.json; do
      if [ -f "$record" ] && /bin/grep -Fq '{successor}' "$record"; then : > digest-already-published; fi
    done
    /usr/bin/env -i HOME="$HOME" PATH="$PATH" GIT_OPTIONAL_LOCKS=0 GIT_CEILING_DIRECTORIES="${{HOME%/*}}" /bin/sh -c "$command" > daemon-digest
  ;; esac
  if [ "{case}" = numbered-record-collision ]; then
    while [ "$#" -gt 1 ] && [ "$1" != -n ]; do shift; done
    /bin/mkdir -p .local/state/routing/launch/sessions
    printf '%s\n' 'reserved by a concurrent writer' > ".local/state/routing/launch/sessions/$2.json"
  fi
  if [ "{case}" = permissive-umask ]; then
    for previous in .local/state/routing/launch/.tmp*/previous; do
      if [ -f "$previous" ]; then
        directory=${{previous%/previous}}
        printf '%s\n' "$directory" > backup-directory
        /bin/stat -c '%a' "$directory" > backup-mode
      fi
    done
  fi
  if [ "{case}" = lost-child ] && [ "$first" = true ]; then : > busy; kill -KILL "$PPID"; exit 3; fi
  if [ "{case}" = lost-unlisted ] && [ "$first" = true ]; then
    (/bin/sleep 6; : > delayed-registration) </dev/null >/dev/null 2>&1 &
    kill -KILL "$PPID"
    exit 3
  fi
  if [ "{case}" = retry-busy ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-child-busy ] && [ "$first" = true ]; then : > busy; exit 3; fi
  if [ "{case}" = retry-baseline ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = retry-union ] && [ "$first" = true ]; then exit 3; fi
  if [ "{case}" = identity-retry-observed ] && [ "$first" = true ]; then exit 3; fi
  if [ "$first" = true ]; then
    case "{case}" in
    identity-queued-job) printf '%s\n' 'backgrounded abcd1234'; exit 0 ;;
    identity-queued-job-error) printf '%s\n' 'backgrounded abcd1234'; exit 3 ;;
    identity-queued-job-cr) printf 'queuing\rbackgrounded abcd1234\r'; exit 0 ;;
    esac
  fi
  if [ "{case}" = stable-pair ]; then
    printf 'replacement' > snapshot.md
    printf 'replacement' > snapshot.card.md
  fi
  start_ms=$(/bin/date +%s%3N)
  if [ "{case}" = identity-stale ]; then start_ms={stale_ms}; fi
  printf '%s\n' "$start_ms" > start-ms
  if [ "{case}" = two-handoffs ] && [ "$first" = false ]; then
    printf '%s,"startedAt":%s}}\n' '{second}' "$start_ms" > started
    stamp=$(/bin/date -u +%Y-%m-%dT%H:%M:%S.%3NZ)
    printf '{{"type":"assistant","sessionId":"%s","timestamp":"%s","message":{{"content":"answer"}}}}\n' '44444444-4444-4444-4444-444444444444' "$stamp" > '{projects}/44444444-4444-4444-4444-444444444444.jsonl'
    printf '%s\n' '44444444-4444-4444-4444-444444444444'
    exit 0
  fi
  if [ "{case}" = reserved-launch-name ]; then
    while [ "$#" -gt 1 ] && [ "$1" != -n ]; do shift; done
    requested=$2
    printf '%s\n' "$requested" > requested-name
    printf '%s,"name":"%s","startedAt":%s}}\n' '{started}' "$requested" "$start_ms" > started
  else
    case "{case}" in
    identity-uuid-job-null|identity-job-start-null) printf '%s,"startedAt":null}}\n' '{started}' > started ;;
    identity-job-start-*|identity-uuid-job-*) printf '%s}}\n' '{started}' > started ;;
    *) printf '%s,"startedAt":%s}}\n' '{started}' "$start_ms" > started ;;
    esac
  fi
  stamp=$(/bin/date -u +%Y-%m-%dT%H:%M:%S.%3NZ)
  turn=$(printf '{{"type":"assistant","sessionId":"%s","timestamp":"%s","message":{{"content":"answer"}}}}' '{successor}' "$stamp")
  case "{case}" in linked-confirmation|linked-stale-answer|linked-wrong-session|linked-old-same-session) ;; *)
    printf '%s\n' "$turn" > '{projects}/{successor}.jsonl'
  esac
  if [ "{case}" = assistant-answers-later ]; then
    printf '%s\n' '{{"type":"assistant","isApiErrorMessage":true}}' '{{"type":"assistant","message":{{"model":"<synthetic>"}}}}' '{{"type":"assistant"}}' > '{projects}/{successor}.jsonl'
  fi
  case "{case}" in
  bound-ack) printf '%s\n' 'Backgrounded (33333333)' 'diagnostic 44444444-4444-4444-4444-444444444444' ;;
  stale-job-*) printf '%s\n' 'backgrounded 33333333' ;;
  labeled-successor|identity-late-listed|identity-other-checkout) printf 'Session ID: %s\n' '{next}' ;;
  identity-mixed) printf 'Session ID: %s\nSession ID: %s\n' '{next}' '44444444-4444-4444-4444-444444444444' ;;
  identity-mixed-job) printf 'backgrounded 33333333\nSession ID: %s\n' '44444444-4444-4444-4444-444444444444' ;;
  identity-wrong-job) printf '%s\n' 'backgrounded 99999999' ;;
  identity-distinct-job|numbered-record-collision|two-handoffs) printf '%s\n' 'backgrounded abcd1234' ;;
  identity-uuid-job-*)
    case "{case}" in
    identity-uuid-job-missing) ;;
    *)
      /bin/mkdir -p .claude/jobs/abcd1234
      sid='{next}' checkout="$PWD"
      if [ "{case}" = identity-uuid-job-other-session ]; then sid=44444444-4444-4444-4444-444444444444; fi
      if [ "{case}" = identity-uuid-job-other-checkout ]; then checkout="$PWD/other"; fi
      printf '{{"state":"working","sessionId":"%s","jobId":"abcd1234","cwd":"%s"}}\n' "$sid" "$checkout" > .claude/jobs/abcd1234/state.json
      if [ "{case}" = identity-uuid-job-stale ]; then /bin/touch -t 200001010000 .claude/jobs/abcd1234/state.json; fi
      ;;
    esac
    printf 'Session ID: %s\n' '{next}' ;;
  linked-confirmation)
    /bin/mkdir -p .claude/jobs/33333333
    /bin/cat linked-job.json > .claude/jobs/33333333/state.json
    printf '%s\n' "$turn" > linked.jsonl
    printf '%s\n' 'backgrounded 33333333' ;;
  linked-stale-answer|linked-wrong-session|linked-old-same-session)
    if [ "{case}" = linked-wrong-session ]; then
      stamp=$(/bin/date -u +%Y-%m-%dT%H:%M:%S.%3NZ)
      printf '{{"type":"assistant","sessionId":"11111111-1111-1111-1111-111111111111","timestamp":"%s","message":{{"content":"recent predecessor answer"}}}}\n' "$stamp" > predecessor-transcript.jsonl
    fi
    /bin/mkdir -p .claude/jobs/33333333
    /bin/cat linked-job.json > .claude/jobs/33333333/state.json
    printf '%s\n' 'backgrounded 33333333' ;;
  identity-job-start-fresh|identity-job-start-missing|identity-job-start-stale|identity-job-start-null)
    if [ "{case}" != identity-job-start-missing ]; then
      /bin/mkdir -p .claude/jobs/33333333
      printf '{{"state":"working","sessionId":"%s","jobId":"33333333","cwd":"%s"}}\n' '{next}' "$PWD" > .claude/jobs/33333333/state.json
      if [ "{case}" = identity-job-start-stale ]; then /bin/touch -t 200001010000 .claude/jobs/33333333/state.json; fi
    fi
    printf '%s\n' 'backgrounded 33333333' ;;
  identity-early-failure|identity-failed-row|identity-current-failure)
    /bin/mkdir -p .claude/jobs/33333333
    printf '{{"state":"failed","sessionId":"%s","detail":"fixture startup failed"}}\n' '{next}' > .claude/jobs/33333333/state.json
    if [ "{case}" = identity-early-failure ]; then /bin/rm started; fi
    printf '%s\n' 'backgrounded 33333333' ;;
  baseline-successor|unrelated-successor|identity-reservation-observed|identity-reservation-failed-setup|identity-retry-observed)
    printf '%s\n' '{successor}' ;;
  identity-diagnostic) printf '%s\n' 'diagnostic 44444444-4444-4444-4444-444444444444' ;;
  roster-successor|identity-*) printf '%s\n' 'backgrounded no-id' ;;
  *) printf '%s\n' '{successor}' ;;
  esac ;;
stop)
  case "{case}" in digest-daemon*)
    /bin/cat daemon-late-order >> '{projects}/11111111-1111-1111-1111-111111111111.jsonl'
    if [ "{case}" = digest-daemon-interactive ]; then exit 4; fi
    if [ "{case}" = digest-daemon-delayed ]; then printf '%s\n' "$2" >> stopped; exit 0; fi
    IFS= read -r worker < daemon-worker
    kill "$worker" || exit 4
    for poll in 1 2 3 4 5 6 7 8 9 10; do
      if [ -f daemon-worker-exited ]; then break; fi
      /bin/sleep .05
    done
    printf '{{"workers":{{}}}}\n' > '{projects}/../../daemon/roster.json'
  ;; esac
  if [ -f real-turn ]; then : > stopped-after-real; fi
  printf '%s\n' "$2" >> stopped ;;
esac
"#
        )
    }
}
