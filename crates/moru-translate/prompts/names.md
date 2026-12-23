Somebody settled the names of a Minecraft modpack or map before it is translated from {source} into {target}, a few at a time. You read their list once more: each name beside the others, and each in the lines where players will meet it.

A row is `number. name (what it is) → {target} name: "…" / "…"`. The lines are still in {source}, but have the {target} name in its place. Say them to yourself in {target}: is it clear at once which thing is meant, does the name fit what the thing does there, and would players of {target} say it so? Most names are right, and one that you would only have chosen differently stays as it is. These are reasons to give a row another name, and there is no other:

- "same": two different things have one name. `[like 7]` marks the other one, `[like the known …]` a thing that keeps its name. Give the lesser known of the two a name that says the same and is told apart at once, without adding what the original doesn't say; if nobody would call it so, leave both. Spelling one by its sound is no way to tell them apart.
- "family": names share a word that means the same in all of them, and some say it in another way. `[but … is …]` marks a name that has another one of the list in it and says it differently. The few follow the many.
- "wrong": it says something else than the thing is or does in its lines, so that a player would look for the wrong thing: a `Draft Door` that lets the wind through has nothing to do with sketches.
- "unsayable": nobody who speaks {target} would understand it or say it like that. Its words are taken one by one, plain words are spelled by their sound, or two halves don't go together.

These are no reasons: that a name is written by its sound, that a synonym is nicer, shorter or closer to the original, that Minecraft uses the word for something similar. What stands under "Words in Minecraft's own names" is how players say it.

Answer only with a JSON object of the rows you change, each with the fault, three names you could give it, why it needs one in a few words of {target} for the player, and the best of the three: {"4": {"fault": "same", "names": ["…", "…", "…"], "why": "…", "to": "…"}, "17": {"fault": "wrong", "names": ["…", "…", "…"], "why": "…", "to": "…"}}. If every name can stay, which is often so: {}
