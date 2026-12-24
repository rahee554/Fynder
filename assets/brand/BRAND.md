# Fynder brand

The mark is an F whose empty corner holds a search lens, and the amber inside the lens is the file it found. The lens cuts into the middle arm of the F, so letter and lens are one drawing and not a letter with a badge.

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
All values are units in a 32-unit square.
- F: stem 8 wide, top arm 7 high, middle arm from 11 to 18. The top arm ends in a 45 degree cut.
- Lens: centre (20, 20), outer radius 8, ring 3, hit radius 5.
- The middle arm ends in an arc of radius 10 round the same centre, which leaves a gap of 2.
- Handle: 45 degrees, at a right angle to the cut of the F. It ends square in the corner (32, 32).
- The stem is a quarter of the height, the same proportion as the stems of the wordmark.

16, 20, 24, 40 and 48 px have their own drawings in `fynder.ico`, with straight edges on whole pixels. 32, 64 and 256 px use the master.

## Colours
| Name | Value | Use | Contrast |
|---|---|---|---|
| Fynder blue | `#3B6EF5` | F and lens | 4.4:1 on white, 3.8:1 on `#1b1e23` |
| Found amber | `#F5A300` | The hit in the lens | 2.1:1 on white, 8.1:1 on `#1b1e23` |
| Field blue | `#2453D6` | Large areas | 6.4:1 with white |
| Found amber, on blue | `#FFC24A` | The hit on Field blue; highlights | 4.0:1 on Field blue |
| Ink / Paper | `#12182B` / `#F4F6FB` | Wordmark and text | |

F, ring and handle carry the shape and stay above 3:1. The amber only adds to it: without it the mark is still an F with a lens.

Amber always means "found": the result, the match, the current item. Do not use it as text on white.

## Rules
- Clear space: a quarter of the mark's height on every side.
- Minimum size: mark 16 px, logo 20 px high. At 16 to 24 px prefer the frames of `fynder.ico` over a scaled `mark.svg`.
- Do not draw the ring or the handle in amber, and do not use the lens alone as the app icon.
- Do not rotate, outline, round, shade or recolour the mark, and do not put it in a tile.
- In running text write "Fynder".

The wordmark is outlined from Archivo Expanded Bold (SIL Open Font License 1.1), the typeface the website uses for headings.
