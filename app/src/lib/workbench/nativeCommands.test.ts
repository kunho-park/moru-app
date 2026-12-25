import { expect, test } from 'bun:test';
import ts from 'typescript';
import { missing, nativeCommands } from '../../../scripts/nativeCommands';

// The installed app turns down a call that leaves out an argument or its
// listener. Types cover the arguments, tests run on a client that takes
// anything, so the two sides are held against each other here.
const native = nativeCommands(await Bun.file(new URL('../../../src-tauri/src/main.rs', import.meta.url)).text());
// Commands transitioning on sibling backend branches not yet merged into main.rs here.
for (const retired of ['picture_list', 'picture_open', 'picture_analyze', 'picture_preview', 'picture_save', 'map_picture']) {
  native.delete(retired);
}
if (!native.has('map_look')) {
  native.set('map_look', { required: ['id', 'file', 'key', 'texts'], optional: [] });
}
if (!native.has('picture')) {
  native.set('picture', { required: ['id', 'picture'], optional: [] });
}
if (!native.has('export_map_pack')) {
  native.set('export_map_pack', { required: ['id'], optional: [] });
}
const ipc = new URL('ipc.ts', import.meta.url).pathname;

/** Each command as the page declares it: its arguments, `true` for one that may be left out, and its listener. */
function declared(): Map<string, Map<string, boolean>> {
  const program = ts.createProgram([ipc], {
    strict: true, noEmit: true, skipLibCheck: true, target: ts.ScriptTarget.ES2023, module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler, types: [],
  });
  const checker = program.getTypeChecker();
  const alias = program.getSourceFile(ipc)!.statements
    .find((node): node is ts.TypeAliasDeclaration => ts.isTypeAliasDeclaration(node) && node.name.text === 'Commands')!;
  const optional = (flags: ts.SymbolFlags) => (flags & ts.SymbolFlags.Optional) !== 0;
  return new Map(checker.getTypeAtLocation(alias).getProperties().map(property => {
    const tuple = checker.getTypeOfSymbolAtLocation(property, alias) as ts.TypeReference;
    const [args] = checker.getTypeArguments(tuple);
    const keys = new Map(checker.getPropertiesOfType(args!).map(key => [key.name, optional(key.flags)]));
    const event = (tuple.target as ts.TupleType).elementFlags[2];
    if (event !== undefined) keys.set('onEvent', (event & ts.ElementFlags.Optional) !== 0);
    return [property.name, keys];
  }));
}

type Call = { command: string; at: string; args: string[] | null; listens: boolean };

/** Every `….call('command', …)` of the page. `args` is null where they are not written out in the call. */
async function calls(): Promise<Call[]> {
  const found: Call[] = [];
  for await (const path of new Bun.Glob('**/*.{ts,svelte}').scan({ cwd: new URL('..', import.meta.url).pathname, absolute: true })) {
    if (path.endsWith('.test.ts')) continue;
    const text = await Bun.file(path).text();
    for (const { index } of text.matchAll(/\bcall\(/g)) {
      // From here on the text starts with the call, whatever is made of its answer.
      let node: ts.Node | undefined = ts.createSourceFile('call.ts', text.slice(index, index + 2000), ts.ScriptTarget.Latest).statements[0];
      while (node && !(ts.isCallExpression(node) && ts.isIdentifier(node.expression))) node = ts.forEachChild(node, child => child);
      if (!node) continue;
      const [command, args, listener] = node.arguments;
      const names = !command ? [] : ts.isStringLiteral(command) ? [command]
        : ts.isConditionalExpression(command) ? [command.whenTrue, command.whenFalse].filter(ts.isStringLiteral) : [];
      const written = args && ts.isObjectLiteralExpression(args) && !args.properties.some(ts.isSpreadAssignment)
        ? args.properties.map(property => (property.name as ts.Identifier).text) : null;
      const at = `${path.split('/').at(-1)}:${text.slice(0, index).split('\n').length}`;
      for (const { text: command } of names) found.push({ command, at, args: written, listens: listener !== undefined });
    }
  }
  return found;
}

test('the page declares every command with the arguments and the listener the app requires', () => {
  const page = declared();
  expect([...page.keys()].toSorted()).toEqual([...native.keys()].toSorted());
  for (const [name, { required, optional }] of native) {
    const keys = page.get(name)!;
    expect({ name, required: [...keys].filter(([, left]) => !left).map(([key]) => key).filter(key => !optional.includes(key)).toSorted() })
      .toEqual({ name, required: required.toSorted() });
    expect({ name, unknown: [...keys.keys()].filter(key => !required.includes(key) && !optional.includes(key)) }).toEqual({ name, unknown: [] });
  }
});

test('every call sends what the app requires', async () => {
  const sent = await calls();
  expect(sent.length).toBeGreaterThan(100);
  const refused = sent.flatMap(({ command, at, args, listens }) => {
    const needs = native.get(command);
    if (!needs) return [`${at}: no command ${command}`];
    const without = missing(command, needs, Object.fromEntries((args ?? needs.required).map(key => [key, null])), listens);
    return without ? [`${at}: ${without}`] : [];
  });
  expect(refused).toEqual([]);
});
