# Captain IDE design decisions (v1)

Agreed with Luke on 2026-12-14. The screens are in this folder (`index.html`
lists them); the live canvas is
<https://claude.ai/artifact/8TbmAHXr2oJ7XZHEx98WXo>.

## Core principle

- **The task is the unit, not the agent.** Agents are ephemeral workers that
  pick up tasks. There is no running-agents list anywhere in the UI; you look
  at tasks, and a task shows who is working on it.

## 1 · Home (task list)

- The home list shows **only top-level (parent) tasks**. Children stay
  collapsed; their open questions and verifier FAILs roll up onto the parent as
  badges (`2 asks you`, `1 FAIL`), with a child-progress bar.
- **Double-click a parent opens its task tree** in place: the same graph as
  plan review, now with live status. No indented subtask list.
- **Captain chat is docked under the task list** in the centre column. It is
  the same session as the Captain status on the left.
- **Left column:** Captain status (running, model, context used, last
  checkpoint) and the **Needs you** inbox. Chat and Needs-you are both kept:
  chat is the conversation, Needs-you is the queue of things blocked on you.
- **Right column:** artifacts **grouped by type** (pull requests, plans and
  reports, wiki, evidence), scoped to the selected parent or All. Every
  artifact links to its task.

## 2 · Needs-you review mode

- "Review tree by tree" steps through one task tree at a time. Nodes with open
  questions or FAILs are lit; you answer in the side panel, then go to the
  previous or next tree.

## 3 · Plans

- **The task tree is the source of truth** (`PLAN.tree.json`). The task section
  of `PLAN.md` is generated from it and never hand-edited.
- **The plan tree is live and editable:** inline model and effort per node;
  right-click menu (break down, add child, blocks, edit brief, delete with
  subtree); drag a node onto another to re-parent.
- **Approve materializes the tree** into task cards 1:1. Agents pick up ready
  **leaves first**.
- **The plan diagram shows plan-time information only** (size, model, effort,
  wave, critical path, blocks edges), never runtime status. Runtime status
  lives in the parent task tree on home.
- **Comments are Confluence-style inline threads** (reply, resolve), stored in
  a sidecar file `PLAN.comments.json`, each anchored to the quoted text it is
  on. Open threads move to their tasks on approve.

## 4 · Task detail

- The live run's terminal is interactive, with two modes: **message the agent**
  (goes through the agent) or **take over the terminal** (you type directly).
- Finished runs are read-only replays.

## 5 · Wiki

- Every artifact links to its tasks and back.
- Docs can be **superseded**: greyed out, linked to what replaced them and why,
  still searchable.
- **Decisions are saved to the wiki automatically**, for example from your
  answer to an agent's question.

## Storage in this folder

- `*.dc.html` and `canvas.json` are the canvas's own files, copied unchanged.
- `support.js` is a small local stand-in for the canvas runtime so the files
  open from disk. It is not the real runtime; if a screen looks different from
  the canvas, the canvas is right.
