# Agents panel

The proposed **Agents** button replaces **Changes** on the bottom bar.
Keep the button available when every agent runs in the background and when no agent has started.
An operator must be able to start an agent or investigate a change without opening an agent pane first.

This document records the December 14–15 design discussions. Backmux v0.6.4 still uses
the [conditional Changes button](../src/console/mux_bar.c). The native panel takes priority over the
[web interface](web-interface-spec.md).

## Open the panel

Use the same floating window controls as Record Manager. Support moving, resizing and closing the panel.
Closing the panel must leave the agents running.

- Select **Agents** to see the agents and their status.
- Drag the title bar to move the panel. Click a visible pane to type there
  while the panel stays open. Click the title bar to resume editing in the panel.
- With an agent active, press `Ctrl-Space d` to review that agent's changes.
- With another program active, use the same shortcut to review changes across agents.
- Show new file activity on the bar even when the panel is closed and the agent has no visible pane.
- Show which agent needs a permission decision. Selecting the request should open the relevant controls.

## Manage an agent

Use shared native controls for the list, filters, buttons and checkboxes.
Keep the selected agent identifiable while switching between changes, history and permissions.

| Control | Intended effect |
| --- | --- |
| New | Prepare an agent with a generated name. Allow editing the name before launch. |
| Rename | Change the selected agent's name without changing its identity. |
| Launch or resume | Start a new session or resume the selected session when the harness supports it. |
| Keep | Retain the selected record during cleanup. Use the existing saved record behavior. |
| Permissions | Group permissions by scope. Highlight the request that is waiting for a decision. |
| History | Search the detailed session history, including activity while detached. |
| Changes | Review files changed by the selected agent or by all agents. |

## Review file changes

Keep a file inbox for each Agent Client Protocol (ACP) agent.
Collect supported file edits independently of the active pane and the panel's visibility.
Show the originating agent and path. Allow filtering by agent and file.
Offer the original content, a comparison and the resulting content. Open the file in the operator's default editor on request.

Distinguish edits reported through ACP from other filesystem activity. If the previous content is unavailable, say so.
Do not imply that an empty inbox proves the working tree is unchanged.

## Verify the design

1. Start with no agent panes. Verify that the button can open the panel and create an agent.
2. Detach two agents. Have both report edits while a shell is active and the panel is closed.
3. Check the notification and the combined list. Confirm each file appears under the correct agent.
4. Focus one agent and invoke the shortcut. Confirm its file list, comparison and editor action.
5. Request permission from a detached agent. Confirm the pending decision identifies the agent, operation and scope.
6. Resume an agent and search its earlier history. Confirm that renaming preserves the history.
7. Mark an ended record **Keep**. Run ordinary cleanup and verify that the record remains available.

The badge count, read acknowledgment rules and history retention limits still need decisions.
