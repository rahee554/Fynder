# Fynder brand

The mark is a folder with a search lens on it: it finds your files. It needs no letter and reads the same at 16 px in the notification area as on a poster.

`preview.png` shows the mark at every size and on every background.

## Files
| File | Use |
|---|---|
| `mark.svg` | Window icons and small UI, on light or dark |
| `mark-on-blue.svg`, `logo-on-blue.svg` | On Field blue |
| `mark-mono.svg` | One-colour use; change the single `fill`. The lens is open |
| `logo.svg`, `logo-dark.svg` | Mark and wordmark, for light and for dark backgrounds |
| `fynder.ico` | Executable, taskbar and tray, 16 to 256 px |
| `icon-256.png`, `social-preview.png` | Stores and package managers; GitHub social preview (1280x640) |
| `build.py` | Draws all of the above and copies them to the app and the site. Change the mark there, not in the files |

## Construction
All values are units in a 64-unit square.
- Folder: 60 wide, 50 high, corners of radius 7. The tab is 20 wide and ends in a 45 degree slope.
- The front starts 13 below the top of the tab, so the back shows as one band.
- Lens: centre (29.5, 36), radius 9.5, line 5.5, round handle at 45 degrees. Lens and handle together sit in the middle of the front.

16, 20, 24, 32, 40 and 48 px have their own drawings in `fynder.ico`, with straight edges on whole pixels. 64 and 256 px use the master.

## Colours
| Name | Value | Use | Contrast |
|---|---|---|---|
| Sky to Azure | `#45A3FF` to `#2463FF` | Front of the folder, from top left to bottom right | 2.6:1 to 4.9:1 on white, 6.3:1 to 3.4:1 on `#1b1e23`; the white lens has 3.6:1 |
| Azure | `#2463FF` | Back of the folder; the lens on Field blue | 4.9:1 on white, 3.4:1 on `#1b1e23` |
| Field blue | `#1F5AE0` | Large areas | 5.8:1 with white |
| Mist | `#A9CBFF` | Back of the folder on Field blue | 3.5:1 on Field blue |
| Found | `#8FE3FF` | Highlights on Field blue: the hit, the current page, focus | 4.1:1 on Field blue |
| Ink / Paper | `#12182B` / `#F4F6FB` | Wordmark and text | |

The outline of the folder never depends on the light end of the gradient alone: the back and the lower edge stay above 3:1 on every background.

## Rules
- Clear space: a quarter of the mark's height on every side.
- Minimum size: mark 16 px, logo 24 px high. At 16 to 24 px prefer the frames of `fynder.ico` over a scaled `mark.svg`.
- Do not use the lens alone as the app icon.
- Do not rotate, outline, shade or recolour the mark, and do not put it in a tile.
- In running text write "Fynder".

The wordmark is outlined from Outfit SemiBold (SIL Open Font License 1.1), the typeface the website uses for headings.
