# Implement task

**Trigger:** `agent:implement` is added to an issue, by Maulik or by an
explore run.

**Goal:** build the issue until the automated checks pass, open one pull
request on top of the open stack, and hand it to the review task. Only one
implement run works at a time, so the factory's pull requests form one linear
stack.

## Steps

1. Find the issue as `common.md` says. Skip pull requests.
2. **Wait your turn.** List open issues labelled `agent:implementing`. If there
   is one, end without changes: that run restarts the queue when it finishes.
   The one exception is a stale lock. If the label was added more than six
   hours ago (see `gh api --paginate $R/issues/<n>/events`), its run died:
   comment on that issue, swap its `agent:implementing` for `agent:blocked`,
   and carry on.
3. **Claim.** Remove `agent:implement` (a `404` means another run took it: pick
   the next or end), then add `agent:implementing`. List
   `agent:implementing` again. If an older issue also carries it, a parallel
   run won: remove your `agent:implementing`, put `agent:implement` back,
   and end.
4. **Gate.** Stop for a human (`common.md`) when any of these hold:
   - an open issue blocks it (`dependencies/blocked_by`, or an open
     `Blocked by #n` line);
   - it needs a change `common.md` forbids;
   - it changes UI that no board in `ToolboxTauri/design/` shows;
   - the acceptance criteria are unclear after reading the issue, its
     collaborator comments and any explore comment.
5. **Pick the base.** List open pull requests whose head repository is
   `lazzyms/toolbox`. The stack top is the one whose head branch is no other
   open pull request's base. No open pull request: base on `main`. Several
   tops: take the highest-numbered and name the others in your pull request
   body.
6. **Branch.** Fetch the base as `common.md` shows and create
   `agent/<issue>-<short-slug>` from `origin/<base>`. If that branch exists on `origin`, add `-2`, `-3`, and
   so on.
7. **Set up** the machine as `common.md` says, then run `npm run test:all`
   in `ToolboxTauri/` once, in the background, to learn which checks already
   fail on the untouched base.
8. **Build** with the `implement` skill's method. Use the `tdd` skill at its
   seams: one failing test, then the code, one vertical slice at a time. Skip
   the skill's closing code review: the review task reads your work cold.
   Follow `AGENTS.md`, including the shadcn rules and the invariants. Every
   user-visible change needs an automated test. Keep UI copy plain, because
   Toolbox's users aren't technical.
9. **Check.** Commit once per finished slice, as `common.md` says. The
   pre-commit hook runs the full suite on each commit; fix what your change
   broke and commit again. A check that also failed on the untouched base
   (step 7) isn't yours: stop for a human and name it. If your own failures
   remain after three full attempts, stop for a human: describe the failure
   in your comment and push nothing.
10. **Open the pull request.** Push the branch, then create the pull request
    through REST, not as a draft (cloud runs can't take a draft out of draft).
    Title: the issue title, then ` (#<issue>)`. Body:
    - **Summary:** what changed and why, smallest picture first.
    - `Closes #<issue>`, noting that a stacked pull request closes its issue
      only once the stack lands on `main`.
    - **Stack:** the base branch and its pull request.
    - **Verification:** each command the hook ran, with its result.
    - **Merge risk:** one-way or two-way door, and the blast radius.
    - Your session link.
11. **Hand off.** Add `agent:review` to the pull request. On the issue, remove
    `agent:implementing`, add `in-progress`, and comment
    `<!-- factory:implement -->` with the pull request link.
12. **Restart the queue.** If any open issue still carries `agent:implement`,
    remove that label from the oldest one and add it back. That fires the
    trigger again. Then end.

If you stop for a human at any step after the claim, remove
`agent:implementing` too, and restart the queue as in step 12.
