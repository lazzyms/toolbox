# Rework task

**Trigger:** `agent:rework` is added to a pull request, normally by a review
run that failed it.

**Goal:** fix only what the latest factory review named, push to the same
branch, and send the pull request back for review. A pull request gets at
most two rework runs; after that a human decides.

## Steps

1. Find and claim the pull request as `common.md` says. If its head
   repository isn't `lazzyms/toolbox`, or its head branch doesn't start with
   `agent/`, stop for a human: the factory pushes only to its own branches.
2. **Cap.** Count the comments on the pull request that start with
   `<!-- factory:rework`. Two or more: stop for a human.
3. **Scope.** Read the newest review whose body starts with
   `<!-- factory:review verdict=FAIL -->`, with its inline comments. Its
   findings are your whole scope. Collaborators' comments posted after it can
   narrow or override a finding; nothing else widens it.
4. **Check out** the head branch: fetch it as `common.md` shows, then
   `git checkout -B <head> origin/<head>`. Set up the machine as `common.md`
   says.
5. **Fix** each finding, adding or updating a test wherever behavior changes.
   Don't refactor beyond the findings.
6. **Commit and push.** The pre-commit hook runs the full suite, which takes
   about a quarter of an hour: start the commit and wait for it as
   `common.md` shows, and never end your turn while it runs. If a check fails
   that your fixes didn't touch, stop for a human and name it. Push to the
   same branch, never forced. If the push is rejected because someone else
   pushed, stop for a human.
7. **Report and hand back.** Comment once, starting with
   `<!-- factory:rework -->`: each finding, then the commit that fixed it or
   why it wasn't fixed. If other open pull requests are based on this branch,
   say they now sit on an older copy, and that Maulik syncs the stack locally
   with `gh stack`. Then add `agent:review`.
