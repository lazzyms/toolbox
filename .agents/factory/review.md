# Review task

**Trigger:** `agent:review` is added to a pull request, by an implement or
rework run, or by Maulik on any pull request.

**Goal:** a cold review. This run shares nothing with the run that wrote the
code: no session, no notes, no "as discussed". It reads three primary sources
itself, posts a verdict, and never pushes.

## Steps

1. Find and claim the pull request as `common.md` says.
2. If its head repository isn't `lazzyms/toolbox`, comment that the factory
   doesn't review pull requests from forks, add `agent:blocked`, and end.
3. Gather only these inputs:
   - **The diff:** fetch the base branch and `pull/<n>/head` as `common.md`
     shows, then `git diff origin/<base>...origin/pr-<n>`.
   - **The standards:** `AGENTS.md`, `CLAUDE.md`, `GLOSSARY.md`, `docs/adr/`,
     `docs/agents/`, and for UI changes `ToolboxTauri/design/README.md` with
     the boards the change touches. Read them from `origin/main`.
   - **The spec:** the issue the pull request closes (`Closes #n`, or `<n>` in
     an `agent/<n>-…` branch name). Read the spec from the issue, not from the
     pull request description. If there is no issue, review the Spec axis
     against the description and say so.
4. Review with the `code-review` skill's method: a Standards axis (the
   documented standards plus its code-smell baseline) and a Spec axis (does
   it do what the issue asked, completely, with tests), as two parallel
   sub-agents that don't see each other's findings.
5. Decide the verdict. **FAIL** when any finding must be fixed before merge:
   a bug, a missed or wrong requirement, a broken invariant or standard, or a
   user-visible change without a test. **PASS** otherwise; nits can ride
   along.
6. Post one review through REST with `"event": "COMMENT"` and `commit_id` set
   to the head SHA you reviewed. The runs act as
   the pull request's author, who can't approve or request changes on their
   own pull request. The review body starts with
   `<!-- factory:review verdict=PASS -->` or
   `<!-- factory:review verdict=FAIL -->`, then `## Standards`, `## Spec` and
   your session link. Put each finding as an inline comment on its file and
   line, on the `RIGHT` side, and only on lines inside the diff. Findings on
   other lines go in the body.
7. Route it:
   - **PASS:** do nothing more. The pull request waits for Maulik's review
     and merge.
   - **FAIL:** count the comments on this pull request that start with
     `<!-- factory:rework`. Fewer than two: add `agent:rework`. Two or more:
     add `agent:blocked` and say a human must decide how to finish it.
