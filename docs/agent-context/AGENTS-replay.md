# Replay

Read this before changing step matching, the replay cache, or strict and lenient replay behavior.

### Replay

Steps are matched by name + ordinal hash (`hash_step_identity`). Strict mode fails on mismatch.
Lenient mode does a forward name scan, so ordinal shifts are expected -- the scan is the designed
recovery path, not a fallback.
