# Toolbox software factory

Cloud agents work Toolbox tickets when a maintainer adds an `agent:*` label.
They explore issues, implement them, review the pull requests cold, and rework
what review fails. Maulik reviews and merges every pull request.

The design follows Matt Pocock's `software-factory` skill
([mattpocock/skills](https://github.com/mattpocock/skills), MIT) and the shape
taught in his course *Software Factories for Real Engineers*. It uses that
skill's terms: task, trigger, run, runner, ticket tracker, git host,
orchestrator and observability platform.

## Services

| Service | Product | Notes |
| --- | --- | --- |
| Ticket tracker | GitHub Issues on `lazzyms/toolbox` | Labels route the work |
| Ticket source | People filing issues | No automated source yet |
| Git host | GitHub | Pull requests stack on one another |
| Orchestrator | Claude Code cloud scheduled tasks | One task per factory task, started by a GitHub label event through the Claude GitHub App |
| Runner | Anthropic-hosted cloud session, Default environment | Ubuntu 24.04. A fresh machine for each run, with no connectors |
| Observability platform | None, deliberately | Each run's transcript is on its task page at claude.ai/code/routines, and every factory comment links its session |

## Tasks

| Task | Trigger | Does | Triggers next | Human re-enters | Stops duplicate work |
| --- | --- | --- | --- | --- | --- |
| [Explore](explore.md) | `agent:explore` added to an issue | Checks the issue against the code, reproduces it, comments findings, routes it | Implement, for small, fully specified issues | Reads the routing; answers `needs-info` or `needs-triage` | The run removes the trigger label first; a `404` means another run has it |
| [Implement](implement.md) | `agent:implement` added to an issue | Builds it until the pre-commit suite passes; opens a pull request on top of the open stack | Review | Merges the pull request; unblocks `agent:blocked` | Same label claim, plus the `agent:implementing` lock: one implement run at a time |
| [Review](review.md) | `agent:review` added to a pull request | Cold two-axis review (standards, spec) of the diff against the issue; posts a verdict and inline comments; never pushes | Rework, when the verdict is FAIL | Reads every PASS before merging | Label claim |
| [Rework](rework.md) | `agent:rework` added to a pull request | Fixes only what the failed review named; pushes to the same branch | Review | Takes over after two rework runs (`agent:blocked`) | Label claim, plus the two-run cap |

Every run reads [common.md](common.md) first: what it may touch, GitHub access
through REST, the labels, claiming, and how to stop for a human.

## Brakes

- **Automated checks:** each factory commit runs `.githooks/pre-commit`, the
  full suite. Runs never pass `--no-verify`.
- **Automated review:** the review task, a separate run that reads the diff
  cold against `AGENTS.md`, the ADRs and the originating issue.
- **Human review:** Maulik reads and merges every pull request. The factory
  never merges, approves or pushes to `main`.

## Throttles and limits

- Only label events start runs. On this public repository, only collaborators
  can add labels, so a stranger's issue or pull request can't start one.
- One implement run at a time keeps the stack linear. The queue restarts
  itself when a run ends.
- Explore routes to implement only issues that are small, unblocked and fully
  specified.
- Review can send a pull request back at most twice; then it's a human's.
- GitHub events beyond the cloud's hourly caps are dropped. Re-add the label
  to retry.

## Known limits

- **Cloud runs are root.** On untouched `main` in a cloud run, the
  pre-commit hook passes everything except `test:native`, where 1,113 tests
  pass and 6 fail. Each of the 6 makes a file or folder read-only and expects
  a write or removal to fail, and root ignores those permissions:
  - `command_tests::read_only_alongside_folder_fails_only_that_file`
  - `kit::common::batch_runner::tests::read_only_folder_reports_unwritable`
  - `kit::common::tests::a_leftover_that_cannot_be_removed_does_not_fail_the_reservation`
  - `kit::common::tests::failed_private_write_leaves_no_public_temp_or_claim_artifacts`
  - `kit::pdf::privacy::tests::a_read_only_folder_fails_each_report_and_points_at_the_output_folder`
  - `kit::pdf::scene::tests::failed_exports_leave_no_output_or_temporary_file`
  Until they skip when run as root, implement and rework runs can't commit:
  they stop for a human, as `common.md` says. Attach those two tasks'
  triggers only once `.githooks/pre-commit` exits 0 on untouched `main` in a
  cloud run.
- **Commits are slow.** Each commit runs the full suite: about 28 minutes on
  the cloud machine with a cold Rust build, mostly the single-threaded
  `cargo test`.

## How a run loads its instructions

Each cloud task's prompt is a short pointer. It tells the run to read
`common.md` and its task file from `origin/main` with `git show`, never from
the working tree. Changing a task means a pull request to these files; the
cloud tasks themselves don't change. A review run starts at the pull
request's head, so reading from `origin/main` stops a pull request from
rewriting its own review.

## Using it

- **Explore an issue:** add `agent:explore`.
- **Build an issue directly:** add `agent:implement`. It waits its turn if
  another implement run is working.
- **Review any pull request from this repository:** add `agent:review`.
- **Unblock:** do what the factory's last comment asks, remove
  `agent:blocked`, and add the task's label again.
- **Stack upkeep:** factory pull requests base on the stack top through REST.
  Runs don't use `gh stack`, which needs GraphQL that cloud runs can't reach.
  Adopt their pull requests into the native stack and sync it locally with
  `gh stack`.

## Setup outside this repository

- Four cloud scheduled tasks on Maulik's claude.ai account, named
  `Toolbox factory: explore`, `implement`, `review` and `rework`. They have no
  connectors, and each has one GitHub trigger: `issues.labeled` with
  `issue.labels` in `agent:explore` or `agent:implement`, or
  `pull_request.labeled` (draft and ready) with `pr.labels` in `agent:review`
  or `agent:rework`.
- The Claude GitHub App installed on `lazzyms/toolbox`. Without it no event
  reaches the tasks.
- Optional: paste [cloud-setup.sh](cloud-setup.sh) into the Default cloud
  environment's setup script, so its packages are cached instead of
  installed on every run.
