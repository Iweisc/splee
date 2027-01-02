#!/bin/bash
set -eo pipefail
# The agent's CLI isn't in the image, because Claude Code isn't ours to redistribute. This installs the one AGENT_MODEL needs into
# the home volume on the first start. If the download fails the container exits, and the restart policy tries again.
if [[ "$AGENT_MODEL" == gpt-* ]]; then
  if ! command -v codex >/dev/null; then
    echo "Installing Codex, on the first start only..."
    curl -fsSL https://chatgpt.com/codex/install.sh | CODEX_NON_INTERACTIVE=true sh
  fi
elif ! command -v claude >/dev/null; then
  echo "Installing Claude Code, on the first start only..."
  curl -fsSL https://claude.ai/install.sh | bash
fi
exec "$@"
