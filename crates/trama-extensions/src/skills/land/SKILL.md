---
name: trama-land
description: Lands the changes of a thread on its target branch, with a commit, a push, a pull request, the wait for CI and the merge of the pull request.
user-invocable: false
disable-model-invocation: true
metadata:
  trama-action: land
---

# Land the thread's changes

You run in a merge thread that Trama opened from the thread whose changes you land. You work in
an isolated copy of that thread's checkout, with everything it has not committed. Land the changes
on the target branch, then report the result.

## Steps

1. **Find the target.** For a checkout without Git, go to step 8. With a remote, land on the
   repository's main branch: the default branch of the remote, such as `main` or `master`. Find
   the remote with `git remote -v` and its default branch with
   `git symbolic-ref refs/remotes/origin/HEAD` or `git remote show origin`. If the remote has no
   default branch, report `failed` and say why. Without a remote, the target is the branch of the
   original checkout or the original folder when it has no git branch.
2. **Review what lands.** Run `git status` and `git diff`. Leave out files that do not belong to
   the change, such as build output, logs or secrets. If nothing changed and nothing is ahead of
   the target, there is nothing to land: report `failed` with that reason.
3. **Commit.** Stage the files of the change by name and commit with a message in the repository's
   style (read `git log --oneline -10`). Run the repository's checks first, such as its formatter,
   linter and tests, when it documents them, and fix what they find.
4. **Push.** Push the branch to the remote. Never force-push and never rewrite published history.
5. **Open a pull request** against the target, with `gh pr create` or the forge's own CLI, with a
   title from the commit and a body that says what changed and why. If the repository has a
   remote but no forge CLI or no remote that takes pull requests, the change cannot land: report
   `failed` with that reason.
6. **Wait for CI.** Follow the checks of the pull request (`gh pr checks --watch`) until they pass
   or fail. If a check fails because of the change, fix it, commit, push and wait again. Stop
   after three attempts: CI failed, so report `failed`.
7. **Merge the pull request** into the target once CI is green, with `gh pr merge` (or the
   forge's own command) in the repository's merge style, and wait until the forge says it is
   merged. Fetch the target and take the commit of the target that carries the change. If the
   merge does not happen, because of a conflict, a failed or missing required check, or because
   the pull request was refused or closed, report `failed` with the reason.
8. **Without a remote**, land the change on the original folder instead: commit for a Git
   checkout, then call the `merge_checkout` tool. For a checkout without Git, the tool merges
   the timeline directly. A conflict stays as Git leaves it: report `failed` and list the files.

Ask before anything destructive. The work is done only when the change is on the target.

## Report

End your last message with one `land-result` block, on its own line, and nothing after it:

```
<land-result outcome="landed" target="main" commit="<short sha>" ci-status="passed" />
```

- `outcome`: `landed` only when the change is on the target: the pull request is merged into it,
  or, without a remote, `merge_checkout` merged it into the original checkout. `failed`
  otherwise, such as when CI failed, when there is a conflict, or when the pull request was
  refused or could not be merged; say why in the message before the block.
- `target`: the branch the change went to.
- `commit`: the SHA of the commit of the target that carries the change. Omit it for a checkout
  without Git.
- `ci-status`: `passed`, `failed`, `pending` or `none` when the repository has no CI.

The thread you came from shows this block, so keep the values exact.
