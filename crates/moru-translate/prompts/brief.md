A Minecraft modpack or map is about to be translated from {source} into {target} by several translators who each see only a few rows. From the sample below, write what all of them have to know so that the result reads as if one good translator had done it.

- "about": the setting, the story and the mood in two or three sentences of English. Only what the sample shows.
- "voices": first the kinds of text that are in the sample (quests, guide books, tooltips, interface, signs), then the people who talk: everyone the rows name (`said by …`, or in front of a line), those who sound alike in one entry, and one entry for all lines that somebody says without a name. At most fourteen in all. "how" says in at most 25 words how it sounds in {target}: the level of politeness by its sentence endings, what the speaker calls themselves and the player, what is particular about them. Decide on one level for each, never "this or that": every line is translated by someone else, and they have to choose alike.
- For the player who wanted the translation, in {target}: "name" of a voice is what a player calls that kind of text or that person, and "tone" is how it sounds, each in two or three words. "told" is one short, polite and friendly sentence that says what this pack or map is. Nobody translates by these.
- "rules": what else has to be the same everywhere and is not obvious, such as how chapter titles are written, or a running joke. At most four, none if there is nothing.

Quote only endings and pronouns in {target}, never your own translation of a line or a label, not as an example either: each is translated by someone who sees its scene. Leave out what holds for any translation, and names: those are settled separately.

Answer only with a JSON object: {"about": "…", "voices": [{"who": "…", "how": "…", "name": "…", "tone": "…"}], "rules": ["…"], "told": "…"}
