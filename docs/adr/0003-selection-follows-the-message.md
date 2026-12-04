# A model change follows a message, never an automatic turn

The model and thinking level a run uses change only when the run takes a message that asks for them. The user's choice is **staged** in the Front-end and travels with the message they submit next; the Core captures it with that message and the run adopts it, as its **working selection**, when it consumes the message. Steering consumed together at one boundary reaches the same next turn, and the latest message that carried a selection governs the batch. Tool boundaries, retries, agent notices and automatic plugin messages never activate a staged choice. A plugin asks for a model change by attaching it to a message it sends (`send_message` with `selection`); the old `set_model` call, which switched at the next request, is gone.

## Why

- **The user never sent a message for a mid-run switch.** Before, picking a model while a Run streamed changed the model for the Run's next request: a response could be half on one model and half on another, and a plugin's `set_model` could do the same to a run the user thought they controlled.
- **Selection follows words.** The user's intent is "answer this with that model". Binding the choice to the message makes that true however the run is interleaved with tool calls, retries and queued steers.
- **One owner for each part.** The Front-end owns the key, the picker and the unsent choice; the Core owns accepted selections, steering consumption and the working selection (ADR 0001: the Core knows nothing about terminal interaction).

## Considered options

- **Next-request switching (the old behaviour).** Simple, but racy in exactly the case users hit: choosing a model while the agent works.
- **Split queued steers by selection, one per turn.** Honours every message's selection, but sends the model a conversation it did not ask for and stretches one boundary into several turns. Rejected for batching: all queued steers reach the same turn, and the latest selection wins.
- **A Core-side "pending model" the user sets directly.** Keeps the choice out of the Front-end, but then an automatic turn or plugin message could consume it, which is the bug again.

## Consequences

- **The plugin protocol breaks.** `set_model` is removed and `send_message` gains `selection`, which took the protocol to major 5 (it has moved on since). There is no shim for the old semantics (velox has no users to keep compatible with yet).
- **A selection that cannot be adopted fails the run that takes the message** (a model no provider offers, a missing credential), rather than silently substituting another model. The Front-end checks a model when it is staged, so this only happens when the world changed in between, such as a reload.
- **A message with no selection has no opinion.** In a batch, it leaves an earlier message's selection standing; alone, it continues on the working selection. Messages a plugin sends without a `selection`, agent notices and tool results never change it.
- **Session history records the selections actually used.** Choosing and exiting without sending leaves the session's last-used selection alone; resume restores it, and `/new` keeps the current one.
- **The footer shows the user's choice.** The staged selection replaces the working selection in the footer, without a `next:` label or a transcript notice. This is presentation only: a streaming response stays on its working selection until the run consumes a message carrying the new choice.
