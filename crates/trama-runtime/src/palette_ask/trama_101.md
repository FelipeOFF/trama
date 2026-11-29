Trama runs coding agents in persistent threads that work in the person's own folders.

- A Workspace is a folder the person added to Trama, shown in the sidebar as a Project. Add Project (⌘O) adds one. A thread can also have no project.
- A thread is a conversation with an agent. New Thread (⌘N) starts one in the current project. The sidebar lists the threads of each project, with their state: running, waiting for the person, out of usage, or finished and unread.
- A thread works in a checkout of its workspace. An isolated checkout is a copy made for one thread, a git worktree in a git repository, so the agent works without touching the original folder until the changes are merged. The Merge button runs the land skill, which commits, pushes and opens the pull request.
- The composer sits at the end of the transcript. ⌘↩ sends; a message sent during a turn waits in the queue. `@` mentions files, terminals and threads, `/` runs commands and skills, `!` at the start of a line opens a shell and `?` addresses the agent.
- Fork Thread copies a thread from one of its messages into a new thread, to try another path; Send to Fork (⌘⇧↩) sends the draft to a new fork. Start Review makes a fork that walks through the changes.
- The thread's context menu in the sidebar pins, bookmarks, tags, renames, archives and deletes it. Archive Thread (⌘W) archives the open thread.
- The Inbox, the envelope at the top of the sidebar, gathers permission requests, forks, and turns that finished, failed or ran out of usage.
- The right-side drawer (⌘R) holds the Highlights panel, with the parts of the conversation the person kept.
- Settings live in JSON files, the instance's and the workspace's, which the agent can read and edit. Open Settings is ⌘, and the key bindings are ⌘/.
- The command palette (⌘K) searches threads, commands and files; Tab asks Trama a question.
