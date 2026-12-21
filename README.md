# Ghost

An AI assistant for Windows: Rust + WebView2, with live voice through Gemini Live.

## Folders

| Folder | What it is |
|---|---|
| `src`, `ui`, `stt`, `skills`, `resources`, `docs`, `tests` | Source |
| `.tools` | Compiler link (mingw) and the Python the live voice uses |
| `dist\Ghost` | The portable app; its `data` folder holds settings, keys and memory |
| `E:\ghost-delete\target` | **Rust build output, outside this folder** |

## Build output goes to E:\ghost-delete

Everything Rust makes while building (`target`: gigabytes, made again on every build) goes to
`E:\ghost-delete\target`, never into this folder. `.cargo\config.toml` sets this
(`target-dir = "../ghost-delete/target"`), and `build-local.ps1`, `make-portable.ps1` and
`dev.ps1` look for `ghost.exe` there.

`E:\ghost-delete` can be deleted at any time to free space: the next build makes it again.
Keep any new throw-away output (caches, temporary builds) there as well, not in this folder.

## Build and run

```powershell
.\build-local.ps1      # builds E:\ghost-delete\target\debug\ghost.exe
.\make-portable.ps1    # gathers it into dist\Ghost (data is kept)
.\dev.ps1              # runs Ghost with its UI in the browser
```
