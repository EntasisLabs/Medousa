# Workshop & Automations

**Audience:** Medousa users who want to reuse scripts, flows, and scheduled work.

On desktop, **Automations** opens a Run list of saved prompts, scripts, and flows.
**Agents** has its own destination for browsing and editing specialists.

## Find saved work

Use **All**, **Scheduled**, **Manual**, or **Paused**, and search by name or
script tags. Each row shows its trigger and the latest result available from
the workshop. A scheduled flow appears once, with its schedule attached.

Select a row to see its overview and recorded runs. Open a run to read its
retained output. Script results are available in Activity and the script editor;
the Run list does not invent a last result when none is recorded.

## Create, run, and schedule

- **New automation → Quick prompt** opens the existing prompt and schedule form.
- **From script** opens the script library, including templates and the editor.
- **From flow** opens the flow library and its editor.
- **Run now** executes a script or replays a flow's saved definition.
- **Pause / Resume** changes an existing schedule without deleting it.
- **Edit schedule and delivery** opens the existing schedule editor.

Prompt schedules currently support editing and pause/resume. Their abbreviated
prompt preview is never used to run an incomplete copy on demand.

Scheduled agent turns use the workshop's main provider and model at the start
of each run unless the schedule specifies its own model. Changing the main
profile applies to the next unpinned run. A model selected for one chat only
applies to that chat. Changing the model leaves scheduled tool permissions intact.

### Keeping schedules across restarts

New local workshops save schedules, delivery targets, and run history to disk
by default. The workshop daemon runs schedules even when you close the app.
The daemon must be running at the scheduled time.

If your workshop uses `in-memory` or `surreal-mem`, keep the daemon running
while you copy each full prompt, tool list, model override, timing, and delivery
target. The list preview can truncate prompts. Verify the saved definitions
before stopping the old daemon. Changing the storage setting alone cannot
recover schedules from a stopped memory-only daemon.

The **Scripts** and **Flows** links below the list keep the existing workbenches
available. On mobile, Automations retains its Scripts, Flows, and Schedules
sections; Agents is a separate destination.

## Activity and reusable flows

Open **Spotlight → Activity** for workshop activity across chats, tasks, scripts,
code, and schedules. Recent tool runs appear beneath their source conversations.
Select tool runs, name the flow, and choose **Create flow** to open a draft in
the flow editor. Creating the draft does not execute it.

For a particular automation, use its **Runs** tab to inspect recorded results.
Activity remains the broader overview of what is happening across the workshop.

## Agents

Open **Agents** to browse, import, edit, or use specialist packs in chat. You can
also create a schedule for a specialist from there.

See [Skills & specialties](../cookbook/skills-and-specialties.md) for more detail.

## Related

- [Getting started](getting-started.md)
- [Channels](channels.md)
- [Custom views & canvas](../cookbook/custom-views-and-canvas.md)
