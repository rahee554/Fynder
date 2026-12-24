import json, sys
try:
    json.load(sys.stdin)
except (ValueError, OSError):
    pass
print("Fynder: read INITIATE.md and docs/TASKS.md; verify toolchain and use isolated worktrees. Never claim unrun tests.")
