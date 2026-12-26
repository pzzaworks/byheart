// Run by `dated.rs` with TypeScript 7, whose compiler is a program of its own
// and answers through an API. Prints what `dated.js` prints.
const [api, project] = process.argv.slice(1);
const { readFileSync } = require("node:fs");
const { dirname } = require("node:path");
const { pathToFileURL } = require("node:url");

const ask = async () => {
  const { API } = await import(pathToFileURL(api));
  const client = new API({ cwd: dirname(project) });
  try {
    // 7.0 opens one project where 7.1 takes a list.
    const snapshot = client.createSnapshot ? client.createSnapshot({ openProjects: [project] }) : client.updateSnapshot({ openProject: project });
    const { program, checker } = snapshot.getProjects()[0];
    const found = [];
    for (const file of JSON.parse(readFileSync(project, "utf8")).files.filter((file) => !file.endsWith(".d.ts"))) {
      const text = readFileSync(file, "utf8");
      for (const item of program.getSuggestionDiagnostics(file)) {
        // "X is deprecated" and "The signature X of Y is deprecated".
        if (item.code !== 6385 && item.code !== 6387) continue;
        const name = text.slice(item.pos, item.end).match(/[\w$]+(?=[^\w$]*$)/);
        const from = item.relatedInformation?.[0]?.fileName;
        if (!name || !from) continue;
        const at = item.pos + name.index;
        const tag = checker.getSymbolAtPosition(file, at)?.getJsDocTags(checker).find((tag) => tag.name === "deprecated");
        found.push({ file, line: text.slice(0, at).split("\n").length, name: name[0], from, note: tag?.text ?? "" });
      }
    }
    console.log(JSON.stringify(found));
  } finally {
    client.close();
  }
};
ask();
