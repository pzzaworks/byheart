// Run by `dated.rs` with the project's own TypeScript: prints every use of
// something that an installed package has marked as deprecated.
const [library, project] = process.argv.slice(1);
const ts = require(library);
if (ts.createLanguageService) {
  const options = ts.parseJsonConfigFileContent(ts.readConfigFile(project, ts.sys.readFile).config, ts.sys, require("node:path").dirname(project));
  const service = ts.createLanguageService({
    ...ts.sys,
    getScriptFileNames: () => options.fileNames,
    getScriptVersion: () => "0",
    getScriptSnapshot: (file) => {
      const text = ts.sys.readFile(file);
      return text === undefined ? undefined : ts.ScriptSnapshot.fromString(text);
    },
    getCompilationSettings: () => options.options,
    getDefaultLibFileName: ts.getDefaultLibFilePath,
  });
  const found = [];
  for (const file of options.fileNames.filter((file) => !file.endsWith(".d.ts"))) {
    for (const item of service.getSuggestionDiagnostics(file)) {
      // "X is deprecated" and "The signature X of Y is deprecated".
      if (item.code !== 6385 && item.code !== 6387) continue;
      const text = item.file.text.slice(item.start, item.start + item.length);
      const name = text.match(/[\w$]+(?=[^\w$]*$)/);
      const from = item.relatedInformation?.[0]?.file?.fileName;
      if (!name || !from) continue;
      const tag = service.getQuickInfoAtPosition(file, item.start + name.index)?.tags?.find((tag) => tag.name === "deprecated");
      found.push({ file, line: item.file.getLineAndCharacterOfPosition(item.start + name.index).line + 1, name: name[0], from, note: ts.displayPartsToString(tag?.text) });
    }
  }
  console.log(JSON.stringify(found));
}
