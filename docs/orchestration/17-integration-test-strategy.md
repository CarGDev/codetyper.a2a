# Integration test strategy

## Problem

The orchestration engine spans the hub, the domain layer, the persistence layer, the dispatcher, and two backends.
A unit test of one function cannot show that a task actually survives a worker crash, a verification cycle, a
checkpointed retry and a recovery decision in sequence — only a scenario that drives several of those together
can.

## Why it matters

The mandatory 23-step scenario (disconnect, mismatch, a new requirement, an absent orchestrator) is the baseline
the rest of this work must not regress. Mapping which test function covers which category of behavior is what lets
a reviewer trust that "it compiles and the unit tests pass" also means "the workflow this was built for still
works."

## Where the tests live

No test case is written in `src/`. Integration tests are one binary per file in `tests/`. Unit tests that need a
module's private items live in `tests/unit/`, at the path that mirrors the module (`src/hub/db.rs` →
`tests/unit/hub/db_tests.rs`), and the module wires them in with `#[cfg(test)] #[path = "…/tests/unit/…"] mod tests;`,
so they still run inside the `codetypera2a` binary's unit-test target. `tests/test_layout.rs` fails on a `#[test]`
or a test file under `src/` and on a file in `tests/unit/` that no module wires in. A bare file name below (for
example `followup_tests.rs`) is in the matching `tests/unit/` folder.

## Current behavior: scenario categories to test functions

Each entry: category — test function — file:line.

- **The mandatory 23-step scenario** —
  `the_whole_workflow_survives_a_mismatch_a_new_requirement_and_an_absent_orchestrator` —
  `tests/unit/hub/server_workflow_tests.rs:10`.
- Communication (routing, ack) — `a_failure_reaches_the_requester_with_its_code_and_the_actions_it_may_take` —
  `server_orchestration_tests.rs:120`.
- Communication — `acknowledging_a_notification_is_recorded_once_with_what_was_done` —
  `server_orchestration_tests.rs:371`.
- Communication — `an_unacknowledged_result_is_sent_again_a_bounded_number_of_times` — `followup_tests.rs:29`.
- Communication — `a_handover_binds_the_execution_and_settles_an_answered_question` — `followup_tests.rs:100`.
- Communication — `a_result_that_finished_while_no_dispatcher_ran_is_still_delivered_after_a_restart` —
  `followup_tests.rs:209`.
- Communication (real backend) — `a_task_wakes_the_agent_once_resumes_its_session_and_completes` —
  `tests/claude_dispatcher.rs:242`.
- Questions — `a_question_is_stored_whole_parks_the_task_and_its_answer_reopens_it` — `server_ask_tests.rs:17`.
- Questions — `a_decision_that_belongs_to_a_person_cannot_be_settled_by_an_agent` — `server_ask_tests.rs:122`.
- Questions — `escalation_cancellation_and_late_answers` — `server_ask_tests.rs:155`.
- Questions — `a_blocker_in_a_result_becomes_a_question_and_a_permission_one_needs_a_person` —
  `server_ask_tests.rs:207`.
- Questions (expiry, escalation — new) — `followup_tests.rs:253` —
  `an_unanswered_question_is_escalated_to_the_user_once_and_its_requester_is_woken_again`.
- Questions (expiry, escalation — new) — `followup_tests.rs:295` —
  `a_question_past_its_own_deadline_expires_and_its_task_fails_saying_so`.
- Questions (detected, not asked) — `a_detected_question_parks_the_task_once_and_is_marked_as_detected` —
  `turn_inspect_tests.rs:55`.
- Questions (classification) — `a_reply_that_ends_by_asking_the_reader_to_decide_is_a_question` —
  `turn_inspect_tests.rs:10`.
- Questions (classification) — `a_claimed_ending_without_a_report_is_told_apart_from_an_unclear_one` —
  `turn_inspect_tests.rs:44`.
- Permission requests (Claude Code hook — new) — `tests/unit/launcher/permission_hook_tests.rs` —
  `a_permission_request_of_a_working_session_becomes_one_question_for_a_person`.
- Execution recovery — `server_orchestration_tests.rs:45` —
  `a_worker_that_forgot_everything_recovers_its_task_and_its_result_reaches_the_requester`.
- Execution recovery — `the_fence_refuses_a_stale_attempt_and_a_foreign_session` — `executions_tests.rs:58`.
- Execution recovery — `a_stale_execution_cannot_overwrite_the_attempt_that_replaced_it` —
  `server_recovery_tests.rs:316`.
- Execution recovery — `two_workers_claiming_one_task_and_two_completions_stay_consistent` —
  `server_recovery_tests.rs:381`.
- Execution recovery — `a_reopened_task_keeps_everything_and_a_finished_one_is_never_reopened` —
  `recover_ops_tests.rs:111`.
- Execution recovery — `a_delivery_that_never_reached_anybody_is_retried_later_within_the_budget` —
  `recover_ops_tests.rs:37`.
- Execution recovery — `a_silent_worker_or_an_agents_own_failure_text_is_left_with_the_requester` —
  `recover_ops_tests.rs:78`.
- Execution recovery (budgets, incl. age/cost — new) — `server_recovery_tests.rs:216` —
  `recovery_stops_at_side_effects_missing_alternatives_and_spent_budgets`.
- Execution recovery (policy, inline) — `tests/unit/hub/recovery_tests.rs` —
  `a_task_that_is_too_old_or_already_cost_too_much_is_not_recovered_again`.
- Task contracts / verification (new) — `a_completed_result_is_verified_before_the_task_counts_as_done` —
  `server_contract_tests.rs:35`.
- Task contracts / verification (new) — `server_contract_tests.rs:117` —
  `the_legacy_update_path_cannot_skip_verification_and_a_task_without_criteria_completes_at_once`.
- Task contracts / verification (new) — `server_contract_tests.rs:155` —
  `a_failed_criterion_sends_the_task_back_for_repair_a_bounded_number_of_times`.
- Task contracts / verification (new) — `server_contract_tests.rs:205` —
  `a_waiver_is_a_reviewers_decision_and_the_harness_can_settle_a_command_check_itself`.
- Checkpoints and resume (new) — `server_contract_tests.rs:242` —
  `a_checkpoint_survives_into_the_next_attempt_and_a_context_reads_as_a_tree_and_a_trace`.
- Check-command runner (new) — `the_exit_code_decides_and_the_evidence_is_the_cleaned_end_of_the_output` —
  `tests/unit/dispatcher/verify_run_tests.rs`.
- Capability routing — `a_known_incompatible_assignment_is_refused_before_anything_is_created` —
  `server_recovery_tests.rs:48`.
- Capability routing — `a_reported_capability_mismatch_is_reassigned_by_the_hub_with_everything_intact` —
  `server_recovery_tests.rs:142`.
- Capability routing — `discovery_says_what_it_knows_and_what_it_does_not` — `server_recovery_tests.rs:97`.
- Capability routing (unit) — `a_denial_wins_over_availability_and_a_stale_report_is_not_trusted` —
  `capabilities_tests.rs:108`.
- Capability routing (unit) — `candidates_are_only_agents_that_positively_have_everything_verified_first` —
  `capabilities_tests.rs:144`.
- Dependencies — `a_two_node_cycle_is_rejected`, `a_three_node_cycle_is_rejected`, `a_diamond_is_a_valid_graph`
  — `tests/unit/hub/deps_tests.rs`, pre-existing.
- Persistence (shape, upgrade) — `migrations_v10_tests.rs:261` —
  `an_upgraded_database_has_the_shape_of_a_fresh_one_and_the_upgrade_can_run_again`.
- Persistence (trigger, backfill) — `migrations_v10_tests.rs:273` —
  `an_old_task_gets_its_execution_on_first_use_and_the_trigger_keeps_it_in_step`.
- Persistence (model, backfill — new) — `what_a_v9_file_held_as_json_is_also_there_as_rows_after_the_upgrade`
  — `migrations_v10_tests.rs:133`.
- Persistence (integrity) — `invalid_rows_are_refused_and_new_rows_go_with_their_task` —
  `migrations_v10_tests.rs:321`.
- Persistence (legacy file) — `v1_database_is_migrated_and_keeps_its_rows` — `tests/hub_schema.rs:173`.
- Persistence API (layering — new) — `transports_and_domain_code_hold_no_sql`, `direct_sql_does_not_spread` —
  `tests/unit/store/tests.rs`.
- Persistence API (transactions — new) — `a_transaction_commits_everything_or_nothing`,
  `a_busy_database_is_waited_for_a_bounded_time_and_then_reported` — `tests/unit/store/tests.rs`.
- Disaster recovery (backup/restore — new) — `tests/unit/hub/recovery_cli_tests.rs` —
  `a_backup_is_a_checked_snapshot_and_a_restore_brings_it_back_keeping_what_it_replaces`.
- Security — `an_agent_cannot_read_or_report_another_agents_task_through_these_tools` —
  `server_orchestration_tests.rs:188`.
- Security — `a_secret_in_a_result_never_reaches_a_task_read` — `server_orchestration_tests.rs:428`.
- Security (credential gate, unit) — `invalid_credentials_are_each_denied_with_their_own_category` —
  `tests/unit/hub/auth/tests.rs:52`.
- Security (credential gate, unit) — `replay_revocation_and_dead_sessions_are_denied` —
  `tests/unit/hub/auth/tests.rs:117`.
- Observability (metrics — new) — `src/hub/operator_view.rs` (inline; also exercises `metrics`) —
  `the_view_lists_open_questions_whole_and_a_tasks_attempts_and_cleans_agent_text`.

## Diagram

```mermaid
flowchart TD
    A[server_workflow_tests.rs: the 23-step scenario] --> B[hub-level: two Hub process objects, one db file]
    B --> C["orchestrator disconnects" = second Hub object]
    D[e2e-test CLI command] --> E[two real hub processes over MCP stdio]
    E --> F[worker-recovers / asks / answered / typed-result flow]
    G[tests/claude_dispatcher.rs] --> H[a real headless claude -p process, stubbed CLI]
    I[server_contract_tests.rs] --> J[criteria, verification, checkpoints, repair, decisions, tree, trace]
```

## Implementation details

- `tests/unit/hub/server_workflow_tests.rs:10` works at the hub level: the "orchestrator disconnects" step is modeled as a
  **second `Hub` process object opened against the same database file**, not a real killed process — it proves the
  hub's own state is consistent across two independent connections, not that a real process crash is handled
  gracefully by the OS layer.
- `codetypera2a e2e-test` (`src/main.rs:59`, `src/hub/e2etest.rs`) runs the worker-recovers / asks / answered /
  typed-result flow across **two real hub processes communicating over MCP stdio**, which is a stronger guarantee
  than the in-process `server_workflow_tests.rs` scenario for the transport layer, but it does not drive a real
  dispatcher or a real backend session.
- `tests/claude_dispatcher.rs` is the one test file in this list that drives an actual headless `claude -p`
  process (via a stubbed CLI script), so it is the closest thing to an end-to-end backend test in the suite.
- `tests/unit/store/tests.rs`'s `direct_sql_does_not_spread` is a ratchet, not a scenario test: it fails the build if the
  amount of direct SQL in legacy hub handlers or the dispatcher goes _up_, which is how the persistence-layering
  migration (document 21) is kept from regressing silently.

## Failure scenarios

Not applicable in the usual sense for this document; see the "not covered" list below for what the test suite does
not exercise.

## Verification

Full suite at the time of writing: 49 test binaries, 1,522 tests, 0 failed (`cargo test`); `cargo fmt --check` and
`cargo clippy --all-targets` clean. One pre-existing test, `tests/cleanup.rs`
`a_dispatcher_of_another_home_survives_and_reinstall_is_verified`, failed once under load and passed on 5 reruns
(a timing flake, code untouched). Re-run `cargo test` for the current count.

## Scenarios NOT covered by an automated test

- A live end-to-end run with a real opencode session and a real Claude Code session driven by this harness: no
  model session was actually driven for this work.
- Native opencode permission/question requests: no opencode integration emits them (document 20); there is
  nothing for a test to drive. Claude Code's permission hook is unit-tested (above), but not against a live
  interactive Claude Code session.
- A dispatcher process crash occurring exactly between the lease sweep's pre-transaction backend lookup
  (`sweep_task_hooked`'s `between_read_and_change()` hook, `src/dispatcher/lease_sweep.rs:159`) and its
  `BEGIN IMMEDIATE` — the hook lets a test land _something_ in that window, but not a real process kill.
- The database reported as "temporarily busy" (`SQLITE_BUSY`) under real multi-process contention — tests exercise
  the SQL logic directly, not concurrent OS processes racing against `busy_timeout`.
- The opencode last-reply shape (`src/opencode/reply.rs`) against a live opencode server: unit-tested against
  synthetic JSON, not a real server response.
- tmux pane behavior for an interactive Claude session, including the new mid-turn detection in
  `src/dispatcher/wake_busy.rs`: unit-tested against synthetic `tmux capture-pane` output, not a real terminal.
- The manual database restore procedure (document 12) end to end, with real processes actually stopped and files
  actually swapped; the new `codetypera2a backup`/`restore` commands are tested, but not cross-checked against the
  separate, automatic pre-migration snapshot path.
- The credential gate exercised through a real minted credential in this release line, since no minter exists
  outside the test suite's own signing helpers.
- `A2A_VERIFY_COMMANDS=1` exercised end to end in a live dispatcher tick against a task-supplied `check` command
  (the command runner itself is unit-tested in isolation, not the opt-in flag's full path).
