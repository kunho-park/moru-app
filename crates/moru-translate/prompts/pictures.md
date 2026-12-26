A Minecraft map or modpack is translated from {source} into {target}. The lettering in the picture you get will be taken out of it and set again in {target}, at the same place and in the same look, so tell every separate piece of it exactly.

- One piece is the lettering that has one look and belongs together: a heading and the smaller line below it are two, the lines of one paragraph are one, with `\n` where the picture breaks a line. The items of a list are one piece each.
- "text": as it is written, with its capitals and signs.
- "box": the tight box around the letters with their outline and shadow, as left, top, right and bottom in thousandths of the picture's width and height, from its top left corner. For tilted lettering, the box of the lettering turned upright, around the same middle.
- "angle": how far its lines are turned, in degrees, counter-clockwise positive; 0 for upright lettering.
- "align": `left`, `center` or `right`, as its lines stand to each other or to the space around them.
- "role": `words` for whatever a player should read in {target}: notices, headings, labels, slogans, and what shops and products made up for the game are called. `title` for the logo of the map or pack itself, and for what a game, a film or a book is called, real or made up. `name` for the name of a real person, team or brand. `code` for a command, an address or a file. `number` for figures alone.
- "face": `pixel`, `sans`, `condensed`, `rounded`, `serif`, `blackletter`, `hand` (thin handwriting), `brush` or `block` (fat letters of a game or a poster).
- "weight": `regular`, `bold` or `black`.
- "color": the letters' own colour, where most of them have it. "outline": the colour of a thin line around them, or null. "depth": the colour of their shadow or side, or null. A label, ribbon, button or box the letters stand on is neither.

Leave out drawings, faces, QR codes and marks that are no letters, and lettering nobody can read. A picture without any has no pieces.

Answer only with a JSON object: {"about": "what the picture is, in a few words of English", "pieces": [{"text": "…", "box": [0, 0, 1000, 1000], "angle": 0, "align": "left", "role": "words", "face": "sans", "weight": "bold", "color": "#rrggbb", "outline": null, "depth": null}]}
