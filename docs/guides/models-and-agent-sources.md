# Models, providers, and runtimes

An ordinary chat keeps its model and execution runtime in the composer. Bots
and connected agents keep their identity attached to their conversation and
open from **Sessions**.

## Choose a runtime

Use **Runtime** below the desktop composer, or **Chat context → Runtime** on
mobile, to choose how an ordinary chat runs:

- **Medousa** uses Medousa's native agent loop with a configured model provider
  or local model.
- **Codex** uses the connected ChatGPT account through the Codex runtime.
- **Cursor** uses the connected Cursor account and models advertised by its session.
- **Hermes** uses the configured Hermes Agent CLI through ACP and its supported providers.

Switching retains the Medousa conversation. A newly created coding runtime receives
recent textual conversation history with its first prompt. The runtime's private
state and tools are not transferred. Its model picker shows the choices advertised
by that runtime.

If Codex, Cursor, or Hermes is not ready, its runtime option opens **Settings →
External Agents** for installation or sign-in. Hermes can also be prepared from the
terminal with `hermes acp --setup`.

## Choose models for delegated agents

In an Assistant chat, ask Medousa to check available models and pick one for
each assignment. For example, “Keep the lead on my current model with high
reasoning. Use a lighter model for asset work. Tell me which settings each
worker received.” You can also name an exact model and reasoning level.

These choices apply to the assignment. They leave your chat and saved defaults
alone. Native coding agents use models from the parent provider. For a new
external agent such as Codex, the runtime must confirm the requested settings
before it gets the task. An existing external session keeps its settings.

If you leave the choice open, Medousa can keep the parent settings for native
coders and the external runtime's defaults for external agents. Some runtimes
don't report their default model or reasoning level. Those values remain unknown.

## Open a Bot or connected agent

Open a named Medousa Bot under **Sessions → Bots**. Its companion and name appear
in the conversation header; select them to view or edit its profile. The runtime
picker is hidden because this conversation belongs to the Bot. Model, mode, and
behavior controls remain available where supported.

Configure Muse, Dots, Instinct, and Grok Bot in **Settings → External Agents**,
then open the named conversation under **Sessions → Connected agents** on desktop
or mobile. Each entry opens that agent's own transcript. To talk to another agent,
open its entry in Sessions. Connected conversations do not have a runtime or model
picker. Selecting the header opens connection details and a management action.

The connection and transcript belong to the selected workshop. When that workshop
is offline, its conversations are unavailable until it reconnects. Removing a
connection does not silently switch an open chat to a different agent.

## Composer controls

On desktop, **Behavior** below the composer contains **Response style**,
**Response depth**, **Reasoning**, and automatic narration. Coding runtimes expose
their supported reasoning controls there. Runtime remains a separate control in
ordinary chats. On mobile, tap the model name to open turn settings.

**Response style** changes how Medousa writes. **Response depth** controls answer
detail; **Reasoning** controls how much the model thinks. **Read replies aloud**
controls spoken narration separately. Response style, response depth, and narration remain workshop settings. The model
and reasoning choice are remembered per chat.

Reasoning choices follow the selected provider, model, and active runtime. Models
with effort controls show their supported levels. Models with a thinking-token
budget show a bounded numeric input. **Model default** leaves the override unset;
**Off** explicitly disables reasoning and appears only where supported. Unknown
models use their default until Medousa can confirm compatible controls.

Each chat remembers reasoning separately for each provider/model on this device.
Switching models and switching back restores that model's choice. A new chat can
inherit the workshop reasoning default when supported; choosing a different model
starts at its default. Changing reasoning in the composer leaves other chats and
the workshop default unchanged.

Coder shows its working folder separately from the mode controls. Tap it to
inspect or open the project. **Worker workshop** selects the destination for
delegated agents; it does not select the coding folder. Task status remains in
the chat header.

## Choose a provider and model

When Medousa owns the loop, open the model picker and choose a provider first,
then a model from that provider. Under **Settings → Medousa Agent**, connect
provider access first and then assign model roles:

- **Conversation model** handles ordinary turns and is also tried first for
  image input when that model supports vision.
- **Image backup** is optional. Set it only when you want a different model to
  handle images that the conversation model cannot accept.
- **Dictation model** transcribes microphone input; it is a separate speech
  route rather than a property of the conversation model.

Each Medousa chat remembers its composer provider, model, and stage routing on
this device, separately for each workshop. Switching chats restores that chat's
choice, including after restarting the app. New chats start from the workshop's
settings; selecting a model in one chat leaves other chats and those defaults
unchanged. Existing chats without a saved choice use their latest main-chat model
receipt when available. Choosing a different model explicitly replaces the saved
choice for that chat.

Accounts, API keys, and custom endpoints live together under **Providers**.
Each access method opens the same quiet detail sheet; model assignment stays
under **Model roles**. Stage routing remains an advanced control for specialized
steps inside a turn.

ChatGPT subscriptions and OpenAI API usage are separate. The OpenAI provider
offers two explicit routes under **Medousa**: **OpenAI · API key** uses public
OpenAI API billing, while **OpenAI · ChatGPT account** uses subscription-backed
model access and keeps Medousa's agent loop. The ChatGPT-account route appears
as ready only when the workshop daemon has a connected native account. Medousa
never silently moves credentials between these routes.

To connect the native route, open **Settings → Medousa Agent → Providers** and
select **ChatGPT account**. In Medousa-Native, open **Settings → Accounts → ChatGPT account**, or choose **ChatGPT account…** from the
chat model picker. The Native card shows the active account and its sign-in
method. Open **Accounts** to switch between saved connections or **Add account**
to start another sign-in. With one saved connection, **Manage account** opens
its controls. Both apps offer these sign-in methods.

- **Codex (legacy, recommended)** is the temporary default. It uses the earlier
  Codex-compatible subscription connection.
- **Sign in with ChatGPT (preview)** keeps registered OAuth and OpenAI's public
  Responses endpoint available. Approve ChatGPT plan usage during sign-in. If
  permission was declined, choose **Enable ChatGPT plan usage** to request it again.

Choose **Continue with ChatGPT**, finish sign-in in your system browser, and
return to Medousa. If the app shows **You're using your ChatGPT plan**, choose
**Got it**. Select an account model from the chat model picker. Both methods
keep Medousa's agent loop and use your subscription's
account access and usage limits.

Legacy is recommended while the subscription-sharing errors reported in
[Codex issue #51043](https://github.com/openai/codex/issues/51043) remain unresolved.
If a registered connection is blocked, choose **Codex (legacy, recommended)** and
**Connect with selected method**, then complete a fresh sign-in. Existing
registered connections remain saved; their tokens cannot authorize the legacy route.

The native app receives the browser callback, and the workshop daemon exchanges,
protects, and refreshes the credentials—including Embedded Personal on phone.
This works with a self-hosted remote workshop through the authenticated native
connection. Tokens and callback codes never enter the webview. The connection
is separate from the desktop-only **Codex runtime** card.

Use the account picker to switch saved connections, which show their sign-in
method, or **Add account** to connect another account or workspace. Separate
methods remain separate even when their emails match. **Sign out** clears the
selected session's tokens and attempts remote revocation; its connection record
is retained for reconnecting. If registered-OAuth revocation cannot be confirmed,
disconnect Medousa in ChatGPT Settings. Sign-in and refresh always use the selected
connection's method; requests do not automatically switch methods.

The picker uses the selected connection's current model catalog, including
its display names and ordering. Switching workshops reloads account status and
models from that workshop's daemon. The ChatGPT provider stays visible while
discovery is pending or unavailable. If discovery fails, its composer panel
shows the error and offers **Refresh models**. Models vary with account access.
After updating Medousa, choose **Refresh models** to discover models newly
available to the selected connection.
Text, image, and file input
are supported when the selected model accepts them. Medousa executes its own
tools; hosted image generation, computer use, speech, and transcription are not
supported by this transport. Legacy connections use the Codex backend; registered
connections use OpenAI's public Responses endpoint. Both succeed only after a
completed response.

**Using ChatGPT plan** identifies this route. **Manage usage** opens
[ChatGPT Settings → Usage](https://chatgpt.com/settings/usage) to review plan limits
and, for registered connections, app access and permitted credits. A plan-usage limit pauses the request and
shows that link. Medousa does not automatically move a failed ChatGPT request to
API-key billing. See OpenAI's [Sign in with ChatGPT guide](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)
and [preview limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations).

To use **GPT-6.3 Astra**, open the model picker and select your provider.

- For **OpenAI · ChatGPT account**, choose **Refresh models** and select Astra if
  your account lists it.
- For **OpenAI · API key**, choose [GPT-6.3 Astra](https://developers.openai.com/api/docs/models/gpt-6.3-astra)
  (`gpt-6.3-astra`). For **OpenRouter**, use [`openai/gpt-6.3-astra`](https://openrouter.ai/openai/gpt-6.3-astra).
- For **Azure OpenAI**, use your deployment name. Medousa recognizes Astra's
  capabilities automatically when the deployment is named `gpt-6.3-astra`.

GPT-6.3 Astra, GPT-6.1 Sol, GPT-6 Astra, GPT-6 Sol, and GPT-6 Luna support
streamed replies, image input, and Medousa's tools. The Astra models and
GPT-6.1 Sol offer **Low**, **Medium**, **High**, **Extra high**, and **Max**.
GPT-6 Sol and Luna also offer **Off**. **Model default** lets the model decide. An
incompatible saved setting uses **Model default**, with a notice in the
reasoning picker. Medousa omits temperature and top-p sampling settings for the
GPT-6 reasoning models on the ChatGPT account route.
Selecting one of these models does not change your other model assignments or
grant account access; availability follows [OpenAI's account and rollout settings](https://learn.chatgpt.com/docs/models).

Completed Medousa replies show a small model receipt below the answer. This is
the successful provider/model route observed by the daemon after fallback, so
it can differ from the model that was initially requested.

When Codex, Cursor, or Hermes owns the loop, the model picker contains only the
choices advertised by that runtime. Runtime selection lives below the desktop composer,
so it is not duplicated inside the model picker.

## Run a private model on iPhone or iPad

On iOS, **Medousa Local** runs MLX models inside the app. The prompt, model
weights, and generated tokens stay on the device; the Embedded Personal daemon
still owns conversation history, tools, and the agent loop.

Manage downloads under **Settings → Connection → Private brain**, then choose a
verified on-device model under **Medousa Local** in the model picker. Keeping
storage management in one place makes incomplete downloads visible and
removable instead of presenting them as usable models. Medousa recommends a
small model for the device and also offers other text and vision checkpoints.
You can paste a full Hugging Face MLX repository ID when you want a compatible
model that is not in the curated list. Downloaded models remain available
offline and can be unloaded to release memory or removed to reclaim storage.

The curated LFM choices separate their jobs: **LFM2.5 2.6B** is the stronger
text, reasoning, and tool-use model, while **LFM2.5 VL 1.6B** remains available
when a conversation needs image understanding.

Desktop keeps using the existing optional local-engine package. Selecting
Medousa Local never silently changes a remote workshop: the model runs wherever
the selected workshop has inference authority.

## Choose General, Assistant, Teacher, Instant, or Coder

Source and mode are independent:

- **General** is for everyday conversation, planning, and research. It does not
  require a project.
- **Assistant** keeps General's conversation, identity, memory, and tools while
  taking ownership of accepted work across agents, workshops, devices, and
  time. It can continue authorized work after you leave the chat or end Live,
  then return a verified result or a concrete blocker. Assistant does not grant
  itself new permissions: assignment approvals, target workshop policy, and
  consequential-action boundaries still apply when they matter.
- **Teacher** is an evidence-first mentor. It connects an unfamiliar idea to
  concepts you already understand, names the relationship between them, and
  helps you predict or apply the idea instead of only supplying an answer.
  Pattern matches are treated as hypotheses, not proof: Teacher distinguishes
  facts, inferences, assumptions, and uncertainty; challenges false premises;
  and verifies current, contested, niche, or high-stakes claims with sources.
  It will give a direct answer when you are stuck, ask for one, or safety
  matters, then reconnect that answer to the underlying model.
  After an explanation it may offer a small optional next step: **Try an example**,
  **Show a worked model**, or **Check my understanding**. In Medousa chat these
  Liquid Markdown action rows send a normal conversational request about the
  current concept. You can also type your choice, ask for a direct answer, or
  decline practice. Teacher waits for your response rather than starting
  background lessons; selecting an option is not evidence of mastery.
- **Instant** keeps General's behavior and agent loop but loads only recent
  conversation context and a compact everyday tool set. MCP capabilities stay
  available through lazy search and invocation instead of preloading every MCP
  tool schema. It is a good fit for quick replies and private models running on
  a phone.
- **Coder** is repository-aware and requires a governed Forge project. Choose or
  create that project from the project control above chat.

General, Assistant, Teacher, and Instant are policies for Medousa's native loop.
Assistant adds an ownership policy to General; Teacher changes its teaching and
evidence policy; Instant changes only the context loaded for the turn. None
changes generation settings. Codex, Cursor, and Hermes own their own agent
policies when selected. Coder's governed project boundary still applies to those
external runtimes, so Medousa launches them inside the project worktree rather
than an arbitrary folder.

## Narrate replies

**Narrate** is independent from the selected mode. Turn it on under the composer
to read each completed assistant reply with the device's system voice, whether
you are using General, Assistant, Teacher, Instant, or Coder. Turn it off without
changing the conversation mode, or use **Read aloud** on a completed reply to
replay only that message.

Narration is a local presentation preference: the written reply remains the
canonical transcript, code blocks are summarized rather than spoken character
by character, and speech is not sent back into the agent loop. Availability and
voice quality follow the system speech engine on the current device.
