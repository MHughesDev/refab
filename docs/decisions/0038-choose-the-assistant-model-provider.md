# The person chooses the Assistant's model: Anthropic, any OpenAI-compatible endpoint, or none

## Status
Accepted (2026-12-03). The owner's product decision. Amends ADR-0028 ("Agents": the Assistant used only the user's own Anthropic key) and ADR-0021 (the Assistant's model). The shared tool layer (ADR-0012, ADR-0021), human-only actions (ADR-0022), the three safety layers (ADR-0005) and CLAUDE.md rules 1–6 are unchanged and binding.

## Context and Problem Statement
The owner asked whether "no accounts and no server" (ADR-0028) still holds if people want to:
- connect a cloud AI provider's API;
- connect a model they host themselves;
- connect Claude Code, Claude Desktop or a custom agent of their own through MCP.

None of these needs a Refab account or a Refab server:
- A cloud model API is an **outbound** call from the PC with the person's own key, as the Assistant already makes to Anthropic.
- A self-hosted model (Ollama, LM Studio, vLLM, llama.cpp's server) is an outbound call to the PC itself or to another machine on the same private network.
- Claude Code, Claude Desktop and custom agents run **on the PC** and reach Refab's local MCP server over stdio or loopback HTTP, each with a grant made in the tray (ADR-0028). They sign in to their own services, not to Refab.

The one thing that would need more is a **remote connector**: claude.ai on the web, the Claude phone app or ChatGPT calling Refab's MCP server from their cloud. That needs a public URL into the PC, which rule 4 forbids. It stays out of scope.

Today the Assistant can only use Anthropic's API. How do we let the person choose another model, without weakening any safety rule?

## Decision Drivers
- No accounts and no Refab server (ADR-0028); everything runs on the person's PC.
- The person's choice of model and spend: cloud or local, paid or free.
- Rule 4: the server only ever connects out; it never listens on a public interface.
- Rule 5: a key goes only to the host it was entered for, is never logged, never seen by a model.
- Rule 6: no agent changes which model or address the Assistant uses, or its limits.
- Safety must not depend on how good or how honest the model is.
- One tool layer: every model sees the same tools; adapters stay thin.

## Considered Options
1. **A provider setting with three choices:**
   - **Anthropic** (the Claude Messages API; the default);
   - **an OpenAI-compatible endpoint**: a base URL plus an optional key, using the widely implemented Chat Completions format with tool calls. One adapter covers OpenAI, OpenRouter, Together, Groq and other clouds, and local servers such as Ollama, LM Studio, vLLM and llama.cpp;
   - **none**: no built-in model; outside agents on the PC work through MCP.

   (chosen)
2. A native adapter per provider (OpenAI, Google, Mistral, Ollama, …). More code and more keys to keep, for the same result as option 1 for nearly every provider.
3. Route every model through a third-party gateway library or service. A new dependency or a new party in the data path, against "fully DIY" and our licence policy.
4. Keep Anthropic only and tell people to use MCP for everything else. Leaves the phone's chat without a model for anyone who wants local or another provider.

## Decision Outcome
Chosen: option 1.

**The setting.** `assistant.provider`: `anthropic` (default) | `openai_compatible` | `none`, with:
- `assistant.base_url`, for `openai_compatible` only, for example `http://127.0.0.1:11434/v1` (Ollama on this PC), `http://192.168.1.20:1234/v1` (LM Studio on another PC) or `https://openrouter.ai/api/v1`;
- `assistant.model`: free text, since IDs vary by provider (`claude-sonnet-5-5`, `llama3.1:8b`, `openai/gpt-…`);
- the existing monthly usage cap and retention.

The provider, base URL, model and limits are **safety** keys (configuration.md, ADR-0037 classes): they pick an address Refab sends data to. Only a person changes them, in the phone's Settings or the Windows app's Settings. The Assistant can only *prepare* a change as a pre-filled human-only `SettingsCard` (ADR-0037). A key is only ever entered in a secure input, never proposed.

**Addresses (rule 4).**
- The base URL must be `https://`, except that `http://` is allowed for a loopback address or a private-network address (RFC 1918, IPv6 unique-local). A name is checked by what it resolves to, on every connection.
- No user name or password in the URL; no redirects followed.
- The server still only connects out. Nothing about this opens a port on the PC.

**Keys (rule 5).**
- One secret per provider: `model-api-key` (Anthropic, as today) and `openai-compatible-api-key`. The second is optional: local servers usually need none.
- The OpenAI-compatible key is **bound to the origin it was entered for** (scheme, host, port). If the person changes the base URL to another origin, the server stops sending the key and asks for it again (`no_api_key`). A changed address can never send an old key somewhere new.
- Keys stay DPAPI-encrypted, never logged, never in a model request body, never on the socket.

**What the model sees and does.**
- The same system prompt, conversation and the tool layer's definitions, in the provider's wire format. The adapter only translates messages, tool calls, tool results and usage; it holds no business logic.
- Cards are placed by the server's card builder from tool results, so they work with any model.
- Features a provider lacks (prompt caching, thinking blocks) are simply not used.
- **Safety does not depend on the model.** A weak, confused or hostile model, local or cloud, has exactly the Assistant grant's scopes, goes through the tool layer, the server's policy and the bridge's gate, and cannot approve, confirm bed-clear, stop on the person's behalf, see a secret or change a safety setting. Approvals, Stop and the kill switch never pass through it.
- A person can run **Check connection**: a short request with one test tool. It reports one of: works; reached, but can't call tools (the Assistant then stays off, with that reason); key refused; or can't reach the address.

**Usage.** The usage meter counts the tokens the provider reports. If an endpoint reports none, the server estimates them from the text length and marks the month's count as estimated. The cap applies either way.

**None.** With `none`, the server makes no model requests at all, and the Assistant reports `turned_off`. The phone's frame (printers, approvals, Stop, the kill switch, settings) works as it does today without a model (ADR-0029). The chat says the Assistant is off and points to the Windows app's Phones & agents page, where Claude Desktop, Claude Code or another MCP client can be connected.

**Outside agents on the PC.** Phones & agents in the Windows app (ADR-0035) offers ready-made set-up for each grant, moved from M3 into W-04:
- Claude Code: the exact `claude mcp add` command for Refab's stdio MCP server;
- Claude Desktop: the JSON block for its configuration;
- any other MCP client: the stdio command, or the loopback HTTP address with its bearer token.

The token is shown once, as today. Optionally, later (package W-07), a one-click **Claude Desktop extension** (`.mcpb`) that starts Refab's stdio server and asks Claude Desktop for the token in its secure field. We confirm the current extension format when we build it.

**Privacy.** The conversation, and what tools return to answer it (printer status, file names, a part's measurements), goes to the endpoint the person chose and nowhere else. With a local endpoint, nothing leaves the person's network. `docs/privacy.md` says so.

### Consequences
- **Good:** still no accounts and no Refab server. People can use a cloud model, a local free model, or none and their own agent.
- **Good:** one adapter covers most providers and local servers. No SDK and no new dependency: the server already has an HTTPS client.
- **Good:** safety stays in the tool layer, the policy and the bridge. A different model changes how helpful the Assistant is, not what it is allowed to do.
- **Bad:** smaller local models call tools less reliably. Check connection catches a model that can't call tools at all; for the rest, the Assistant may be less capable, and we say so in Settings.
- **Bad:** "OpenAI-compatible" servers differ in details (usage fields, tool call streaming, error shapes). The adapter handles the common format and is tested against recorded responses from Ollama, LM Studio, vLLM and OpenAI-style clouds.
- **Bad:** a second key and an address to validate. The key bound to its origin and the address rules keep that safe.

## More Information
Specs to change before code (package M1-29):
- `configuration.md` ("Assistant": the new keys, their types and classes);
- `app-socket.md` (provider adapters, the degraded states with `turned_off`, Check connection, both keys, usage estimates);
- `safety-policy.md` (address rules; keys bound to their origin; provider settings person-only);
- `app-ui.md` and `desktop-app.md` (Settings → Assistant; the chat when the Assistant is off; Phones & agents set-up text);
- `docs/privacy.md`.

Remote connectors (claude.ai web, the Claude phone app, ChatGPT) stay out of scope: they need a public URL into the PC (rule 4).
