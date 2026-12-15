# Explore task

**Trigger:** `agent:explore` is added to an issue.

**Goal:** check the issue against the code, leave findings an implementer can
build from, and route the issue. An explore run never pushes and never
commits. Scratch experiments are fine; leave them uncommitted.

## Steps

1. Find and claim the issue as `common.md` says. Skip pull requests: an item
   from the issues endpoint with a `pull_request` key is one.
2. Read the issue, its comments (collaborators' only count as input), its
   labels, its sub-issues and blockers, and any ADR or glossary term it uses.
3. Check every claim the issue makes against the code. Cite `file:line`.
   Reproduce bugs where you can: a scratch script, or a failing test you don't
   commit. For a bug, find the root cause with the `diagnosing-bugs` skill's
   method (build a loop that goes red, minimise, hypothesise, instrument), but
   don't fix it.
4. Pick exactly one outcome:

   | Outcome | When | Labels |
   | --- | --- | --- |
   | Ready for the factory | All of: clear acceptance criteria; no open blocker; fits one modest pull request; no UI change that a design board doesn't already show; no new dependency, release, updater or signing change; no product decision left open | add `agent:implement` (this starts the implementer); remove `needs-triage` |
   | Needs the reporter | Facts are missing that only the reporter has | add `needs-info` |
   | Needs Maulik's decision | A product, design or scope question is open, or it isn't a bug | add `needs-triage` |
   | Needs a person to build it | Design board work, signing or release work, or manual checks on real macOS or Windows machines | add `ready-for-human` |

   Never close the issue. If it should be closed, recommend that under "Needs
   Maulik's decision".
5. Comment once, starting with `<!-- factory:explore -->`:

   - **Summary:** one or two sentences.
   - **What I checked:** each claim, then what the code shows (`file:line`).
   - **Reproduction:** the steps or test, and the result. If you could not
     reproduce it, say what you tried.
   - **Where the change goes:** files, functions, and the root cause for a bug.
   - **Acceptance tests:** the automated tests that would prove it done.
   - **Outcome:** the row you picked and why.
   - Your session link.
