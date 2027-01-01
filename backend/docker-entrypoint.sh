#!/bin/bash
set -eo pipefail
# Claude Code isn't ours to redistribute, so the image doesn't ship it. This installs it into the home volume on the first
# start. If the download fails the container exits, and the restart policy tries again.
if ! command -v claude >/dev/null; then
  echo "Installing Claude Code, on the first start only..."
  curl -fsSL https://claude.ai/install.sh | bash
fi
exec "$@"
