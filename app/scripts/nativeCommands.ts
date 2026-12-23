/** What each command of the installed app needs, as `src-tauri/src/main.rs` declares it. */
export type NativeCommand = { required: string[]; optional: string[] };

/** Tauri hands these over itself. */
const given = /^(?:State<|AppHandle\b|(?:tauri::)?Webview\b)/;

/** The top-level parts of `text`: commas inside `<…>` belong to a type. */
function parts(text: string): string[] {
  const found = [''];
  let depth = 0;
  for (const letter of text) {
    if (letter === '<') depth += 1;
    if (letter === '>') depth -= 1;
    if (letter === ',' && depth === 0) found.push('');
    else found[found.length - 1] += letter;
  }
  return found.map(part => part.trim()).filter(Boolean);
}

function command(args: string): NativeCommand {
  const needs: NativeCommand = { required: [], optional: [] };
  for (const arg of parts(args)) {
    const at = arg.indexOf(':');
    const type = arg.slice(at + 1).trim();
    if (given.test(type)) continue;
    const name = arg.slice(0, at).trim().replace(/_(\w)/g, (_, letter: string) => letter.toUpperCase());
    needs[type.startsWith('Option<') ? 'optional' : 'required'].push(name);
  }
  return needs;
}

export function nativeCommands(main: string): Map<string, NativeCommand> {
  const found = new Map<string, NativeCommand>();
  const listed = /^commands! \{\n([\s\S]*?)^\}/m.exec(main)?.[1] ?? '';
  for (const [, name, args] of listed.matchAll(/(\w+)\s*\(([\s\S]*?)\)\s*->/g)) found.set(name!, command(args!));
  for (const [, name, args] of main.matchAll(/#\[tauri::command\]\s*(?:async\s+)?fn (\w+)\s*\(([\s\S]*?)\)\s*(?:->|\{)/g)) {
    found.set(name!, command(args!));
  }
  return found;
}

/** Tauri's own answer to a call that leaves out `args` or its listener, or null when nothing is missing. */
export function missing(name: string, needs: NativeCommand, args: object, listens: boolean): string | null {
  const key = needs.required.find(key => key === 'onEvent' ? !listens : !(key in args));
  return key ? `invalid args \`${key}\` for command \`${name}\`: command ${name} missing required key ${key}` : null;
}
