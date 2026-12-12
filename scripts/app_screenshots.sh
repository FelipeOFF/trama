#!/bin/sh
# Takes the screenshots of the desktop app for the review (L21): the empty center with the τ, the
# sidebar with a thread open on its transcript and grouped actions (image 3), the composer with a
# draft (image 8), its pasted image folded under "image ⌄" and a large paste kept as an
# attachment (#140), a permission request as a card in the transcript, a turn waiting for the
# usage limit (#138), the thread without a project (#155): the "New Thread in" menu with
# "No Project" and the open thread, whose bar shows no checkout, and an earlier prompt edited in
# place, with the warning that sending removes the later messages (#141), and the fork (#142): the
# send menu with "Send to Fork", the transcript's menu with "Fork Thread" and "Start Review", and
# the fork open below the thread it came from, in its own copy of the checkout and with the
# introduction "This fork is isolated from its parent thread" (L43), and the thread's context menu
# in the sidebar (#143): its items, "Copy Options", a thread renamed in its row, the "Pinned" and
# "Bookmarks" sections with a merge indicator, "Thread Details" and the confirmation of "Delete",
# and the sidebar's groupings (#144): the filter menu, the "Unread" section, the grouping by time
# and by state, the limit per project with "Show more" and a thread dragged to a new place, and the
# child threads (L53): the limit of children under a parent with its own "Show more", and the menu
# of an archived thread with "Unarchive", and the tags (#145): the dots in the rows, the thread's
# menu with the color shortcuts and "More Tags…", the menu with the favorite tags (#158), the tag
# manager and its editor, "Show Tag Names" and the grouping by tag, and the local Inbox (#152): the
# open request, a turn that finished and
# one that failed and the fork (L59), under "All" and under "Unread", and "New Thread in" (#156):
# the menu with the projects and "No Project", the project's menu with "New Thread in…" and the
# empty thread it opens in the project, and the inline terminal (#146): the `@terminal:` picker
# with the project under "New Terminal" and a shell in place of the draft, beside the avatar, with
# its header (#174), then in the background with the composer bar's "Background Terminals" menu and the
# count in the sidebar, and the composer's prefixes (#147, #173): the `@` picker with its
# categories, the mentions filtered by a typed letter with the checkout's folders and files, and
# the `/` picker with the commands and the skills, and
# the drawn blocks of the transcript (#148): a Mermaid diagram and a display formula, the diagram
# under its "Source" tab, and a diagram and a formula that do not draw, shown as code, and the
# Destaques (#149): the right-side drawer with the empty Highlights panel, the transcript's menu
# with "Highlight Selection", the note of a new highlight, the panel with the thread's highlights
# tinted in the transcript, and a highlight the panel jumped to, and "Add Project to Thread"
# (#150): the menu of the bar's folder button and the bar with the project attached, and the
# composer bar's controls (#151): the ring's menu with the bar of the use, its trigger and the
# actions, then with the context breakdown by category and by tool (#168), and the model
# selector with the catalog, without the runner selector (L64), and the Merge button
# (#153): its menu with the built-in skill and "Create Merge Skill", the land thread that ran it and
# the thread it came from with the `<land-result>` in its transcript and its row, and the
# composer's Vim mode (#154): a draft in normal mode, a word selected in visual mode and a line
# opened with `o` in insert mode, and the final fixes of the M6a (#159) in the screens above:
# the filter menu with a row per limit, the `/` picker with /compact, /add-project and
# /change-model, and the bar without the runner selector, and the pending items after the alpha
# (#162): the "18ms" of the command's card in the thread above, and the rail of the person's
# messages in a thread of three questions scrolled to the second, with the card of its dash: the
# prompt, the summary of its turn, who sent it, the model, when and the keys (#171), and the draft of the empty
# thread (#166): the avatar beside its first line and ⌘A selecting only the draft, and its context
# breakdown before the first request with Tool Definitions apart (#181), and the
# parity after the alpha (#160): the Inbox under the header of each day, with a notification
# selected and marked read alone, the "Work In" menu of the empty thread, "Search projects…" and
# the model selector's search with a query, and the search of Vim mode with `/`, the stars of the
# tag manager, the project row's "…" menu as print 8, every project removed with "All projects
# removed", "All Projects" in the filter menu, "Unpin All" of Pinned and a highlight selected with
# the panel's keys, and the account menu of the sidebar's footer (#167), and the subagents
# (#169): the parent unfolded with the robot, the guide and the status of each subagent and their
# cards in its transcript, the bottom bar's "Subagents" list, and a subagent's thread with "←",
# what the parent sent it and the composer closed, and the native subagents (#184): the parent
# unfolded with the child its `spawn_subthread` started and the one waiting for a slot, "Queued"
# (#186), their cards after the calls and the line of the report, the child open in a tab of the
# file pane beside its parent, with "Open as Primary" (#210), and the child's thread with the
# composer open, and their control (#187): a child still running with "Stop Subagent" under the
# message it sent its parent with `send_agent_message`, its own thread with "Stop Subagent" in the
# header (#190, L114), and then stopped from its card, with
# "Stopped", the line of the report and the stop on its row in the sidebar, and the filter menu as
# print 25 (#172): its rows
# with the choice in effect, the Sort by submenu and the Projects submenu, and the agent's
# background commands (#175): "Received a terminal update" unfolded in the transcript with the
# sidebar's icon, and the composer bar's menu with the command spawned by the agent, and the
# Mermaid frame (#176): a flowchart as the print of 28/11 with its tabs and controls, and its
# second node focused with ↩ and ⇥, and the comments on the transcript (#177): a comment being
# written under its excerpt, with the edit and "Turn Into Note" icons, and the message sent with
# "1 comment" open on the excerpt and the comment, under the card with the agent's reply, and the
# command palette (#178): empty with the recent files, the quick actions and the recent threads,
# filtering commands, threads and files, and in the Ask mode with the answer and the command it
# names, and the decisions after the alpha (#180): the filter menu's Subthreads submenu with
# "Merge" and the limit of children at 10, and the ring's menu with "Soft Compaction" on and
# "Automatic Compaction" off in the thread, and its part 180b: the draft with the link of "Ask
# about using Trama" to the built-in `trama-help` skill, the comment not sent that comes back when
# the thread opens again, the agent's reply streaming into the comment's card, and the turn the
# notice of a background command opened by itself, and the comments not sent (#196): the stack
# above the composer with one comment and with three, folded, and the turn of comments alone, and
# the attribution highlights (#209): a source with the thread's lines and the person's colored apart,
# and the popover of a line the thread wrote, from
# sample data in a temporary instance (never
# ~/.trama). The request comes from a turn on a local
# fake provider, with no network.
#
# Usage: scripts/app_screenshots.sh [output directory]
# The default directory is target/screenshots. The renderer is GPUI's, off screen, so the
# screenshots have no window chrome (traffic lights and shadow) and need no screen recording
# permission.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target/screenshots"}
mkdir -p "$out"
out=$(cd "$out" && pwd)

cd "$root"
cargo run --quiet -p trama-app --example screenshots -- "$out"
