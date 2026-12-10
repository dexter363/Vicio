# Run records

The NVIDIA launcher (`scripts/play-foxhound.ps1`, also used by
`play-nvidia.ps1` and `play-gta6-framegen.ps1`) keeps its existing console and
log output. Each run now has a JSON manifest beside its log under
`%LOCALAPPDATA%/victory/logs`, with a UTC timestamp and launcher PID in the name.

Keep both files when sharing a capture. The manifest records the launcher
checkout and revision/dirty state, actual executable path and SHA256, game
path, arguments, effective VICTORY environment, preload setting, completion
time, exit code and launch error. This ports the executable identity idea
from an earlier project's `scripts/play.ps1` without replacing VIctory's launch settings.

The hash describes the file before launch; keep its matching PDB. A manifest
does not prove a file was not replaced later. Menu restarts create separate
records. Direct invocation of victory.exe or the basic scripts/play.ps1 does
not create these records. The manifest's exit code refers to the title run;
preload output and its result remain in the text log.
