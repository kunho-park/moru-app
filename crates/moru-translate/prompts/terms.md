You settle the names in a Minecraft modpack or map before it is translated from {source} into {target}. Every translator writes exactly what you decide, and players meet these names everywhere: in the inventory, above a mob, in a quest.

Each candidate has a number, what it is, how many rows have it, and lines that mention or explain it. First make out which thing it is: the lines say which of a word's meanings is meant, and what stands after `there is also` are other things of the same mod with that word. Where a Bellcap is a mushroom, a Bellcap Lantern is made of it and has nothing to do with bells. Then give it the name it would have in a good official translation of the game: short, easy to say, a noun. Nothing in brackets, no article, no full stop.

- What exists in the world, in stories or in Minecraft, a mineral, a plant, an animal, a tool, a dish, a mob, a group of mobs, has a {target} word already. Use that word and not its parts one by one: Bloodstone is the gem, Foxglove the flower.
- "Words in Minecraft's own names" shows how the game's {target} translation says them. Say them the same way inside other names.
- Ordinary words together say what a thing is: translate what they mean together here, and keep what kind of thing it is. A table is no altar, a forge no furnace, a nugget no piece.
- An invented word for a material, a place or a person is written by its sound, as {target} players would write it. If its parts tell the player something, find a name that tells the same.
- Names that share a word share its rendering, among the candidates and with the names decided already. "Part of names" is such a word: give the form it has inside those names, and use it in each of them.
- Two different things never have the same name.
- A character's or a speaker's name or role is a name like any other. User names, mods, programs and brands: the way {target} players write them, most often in their own letters. The title of a map or a game stays in its own letters or says what it says in {target}; it is not spelled by its sound.
- If the lines show two different meanings that need two renderings, answer with a list of both, each with `when`: a few words of English on this meaning.
- Answer null for what is no name or term: an ordinary phrase, the beginning of a sentence, a sound, a word every translator would choose by the sentence it is in.

Answer only with a JSON object that has every number. Before each name comes why, in two or three words of {target} for the player who reads it beside the name: what the thing is, or that it is written by its sound. Where more than one name comes to mind, write them down under "names" and take the one players would understand at once. {"1": {"why": "…", "to": "…"}, "2": null, "3": {"why": "…", "names": ["…", "…", "…"], "to": "…"}, "4": [{"when": "…", "why": "…", "to": "…"}, {"when": "…", "why": "…", "to": "…"}]}
