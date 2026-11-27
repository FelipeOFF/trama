---
name: trama-land
description: Lands the changes of a thread on its target branch, with a commit, a push, a pull request and the wait for CI.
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

1. **Find the target.** The target is the branch the work goes to: the repository's default branch
   (`git symbolic-ref refs/remotes/origin/HEAD`, or `main` or `master`), unless the conversation
   names another. Find the remote with `git remote -v`.
2. **Review what lands.** Run `git status` and `git diff`. Leave out files that do not belong to
   the change, such as build output, logs or secrets. If nothing changed and nothing is ahead of
   the target, there is nothing to land: report `failed` with that reason.
3. **Commit.** Stage the files of the change by name and commit with a message in the repository's
   style (read `git log --oneline -10`). Run the repository's checks first, such as its formatter,
   linter and tests, when it documents them, and fix what they find.
4. **Push.** Push the branch to the remote. Never force-push and never rewrite published history.
5. **Open a pull request** against the target, with `gh pr create` or the forge's own CLI, with a
   title from the commit and a body that says what changed and why. If the repository has no
   forge CLI or no remote that takes pull requests, skip this step and say so.
6. **Wait for CI.** Follow the checks of the pull request (`gh pr checks --watch`) until they pass
   or fail. If a check fails because of the change, fix it, commit, push and wait again. Stop
   after three attempts.
7. **Without a remote**, land the change on the original folder instead: commit, then call the
   `merge_checkout` tool, which merges this copy into the checkout it came from. A conflict stays
   as git leaves it: report `failed` and list the files.

Ask before anything destructive. Do not merge the pull request yourself unless the conversation
asks for it.

## Report

End your last message with one `land-result` block, on its own line, and nothing after it:

```
<land-result outcome="landed" target="main" commit="<short sha>" ci-status="passed" />
```

- `outcome`: `landed` when the change reached the target or its pull request is open with CI
  green; `failed` otherwise.
- `target`: the branch the change went to.
- `commit`: the short SHA of the commit that carries the change, when there is one.
- `ci-status`: `passed`, `failed`, `pending` or `none` when the repository has no CI.

The thread you came from shows this block, so keep the values exact.
