# Desktop chat

For each enabled chat connection Bridge requests GET /v1/models and uses the
first model ID for streaming POST /v1/chat/completions. The request contains
model, messages, stream and max_tokens. Session history belongs to the local
client. New session clears it. Clear hides the displayed log and clears the
draft. Restore reveals hidden messages. Neither action deletes server data.

Use /help or Commands for local help. Optional server-specific help belongs
in chat-profile.json in the application configuration directory. Its endpoints
object maps each exact configured endpoint URL to a multiline string. Separate
a command from its description with a tab or two spaces. Clicking a command
only fills an empty draft. Review it before sending.

Bridge does not poll server session state or control remote processes.
Keep any custom service management or protocol translation outside this client.
