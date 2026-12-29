# Local mode settings

`clipy local setup` saves these choices, `clipy local status` shows them, and
environment variables override the saved file for one run.

## Spoken language

If you know the spoken language, set `transcription.language` in the local
config file. For example, to transcribe Spanish on-device, download the
`multilingual` model and use this setting.

```json
{ "transcription": { "kind": "local", "model": "multilingual", "language": "es" } }
```

`CLIPY_TRANSCRIBE_LANGUAGE` overrides the file for any transcription engine.
Use a two-letter ISO 639-1 code supported by your model. Codes are saved in
lowercase. To use the engine's default, omit the field and unset the env var.
The `english-fast` model accepts only `en`.

## A model for spoken moments

To let a model pick spoken moments too ("this button", "it breaks here"), start
Ollama and run `ollama list`. Use the name from the `NAME` column, including
its tag. If you have no models yet, `ollama pull qwen2.5:3b` installs the one
used in this example:

```bash
export CLIPY_MODEL_PROVIDER=ollama
export CLIPY_MODEL=qwen2.5:3b
clipy local status
clipy record --local --mic
```

On Windows, set the same variables in PowerShell:

```powershell
$env:CLIPY_MODEL_PROVIDER = "ollama"
$env:CLIPY_MODEL = "qwen2.5:3b"
clipy local status
clipy record --local --mic
```

Or in Command Prompt:

```bat
set CLIPY_MODEL_PROVIDER=ollama
set CLIPY_MODEL=qwen2.5:3b
clipy local status
clipy record --local --mic
```

For LM Studio or a custom endpoint, see the [provider settings](../packages/config/README.md).

Hosted providers work the same way (`openrouter`, `openai`, `gemini`, `groq`)
with `CLIPY_MODEL_API_KEY`, or save the choice with
`clipy local setup --model-provider ...`.
