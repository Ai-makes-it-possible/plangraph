# FEEDER-WSL-RAM-AND-CPU-PRESSURE

Outcome. Admit WSL writers using effective Windows and WSL free memory and refuse new writers above the CPU pressure threshold.

- plan_source. Keeper card FEEDER-WSL-RAM-AND-CPU-PRESSURE and D-6826, slice 2 of the FEEDER-LIVE-ALL-HOSTS replan.
- base commit. d948affa1da9565f12c58fb981bbf2dbc04974ad
- implementation commit. d900963a3
- card SHA-256. 3f4f655c00207fae49daefc8cab016cf8078241b2dc790b2d4d0a434ca99cd36
- tree SHA-256. 55533226b61999283fc8e67feb32ed15f6aa79c777f334c503218b6666b1baff
- evidence_after_deploy. Deploy the rebuilt CLI and policy to approved hosts. Verify the Windows RAM reading in a dry run before enabling the WSL timer.

## Decisions

- D1. WSL MemAvailable can overstate the memory that Windows can supply. Sustained CPU pressure is an independent admission constraint.
- D2. Cap WSL MemAvailable at Windows free memory minus the configured Windows floor when the Windows reading is available. D-7462 uses WSL MemAvailable above the normal floor after a failed Windows read and records `windows_ram_live_probe`. A fresh cached reading remains visible in readback. `capacity.rs::sample` applies the RAM inputs and `windows_ram.rs::powershell_command` picks the configured executable when available and uses the discovered interop socket for either executable when the environment supplies none. Read PSI some avg300 where available and apply the existing load fallback when PSI is absent.

## Entry points

- E1. Live resource sampling in rust/plangraph-cli/src/feeder/capacity.rs and windows_ram.rs.
- E2. Feeder admit and the runtime capacity decision.

## Acceptance

| Row | Entry | Observable result | Evidence |
| --- | --- | --- | --- |
| B1 | E1 | A usable Windows reading caps WSL RAM. A failed read leaves WSL RAM available above the normal floor and emits a notice on live ticks and dry decisions. | X1 |
| B2 | E2 | PSI above the policy threshold refuses with the measured value and threshold. At the threshold, other resources decide. | X2 |
| B3 | E2 | The decision reports both RAM views, the Windows reading source and the PSI or load fallback source. | X3 |

## Verification

- X1. `configured_powershell_precedes_the_stock_executable`, `on_wsl_the_windows_free_memory_less_its_floor_caps_the_sample` and `an_unreadable_windows_side_uses_wsl_memory_and_says_why` cover probe selection and capacity sampling. `live_tick_can_launch_after_the_windows_probe_fails` exercises the live feeder with a fake spawner. `readback_surfaces_the_live_windows_probe_and_principal_without_writes` uses a cached zero value to prove the cache cannot cap fallback RAM.
- X2. cpu_pressure_refuses_above_the_limit_and_admits_at_the_limit and psi_text_gives_some_avg300_and_other_text_gives_none.
- X3. live_decision_reports_ram_budget_and_psi_pacing.

## Scope and reuse

- R1. Reuse the bounded host command adapter and the existing free-RAM writer budget.

## Open points for design approval

None.
