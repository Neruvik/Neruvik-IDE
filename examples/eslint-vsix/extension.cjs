'use strict';

const { createRequire } = require('node:module');
const { dirname } = require('node:path');
const vscode = require('vscode');

function activate(context) {
  const collection = vscode.languages.createDiagnosticCollection('eslint-sample');
  const requestedVersions = new WeakMap();
  let active = true;

  async function lint(document) {
    const { fileName, uri, version } = document;
    if (document.languageId !== 'javascript' || uri.scheme !== 'file'
        || requestedVersions.get(document) === version) return;
    requestedVersions.set(document, version);

    const text = document.getText();
    let diagnostics;
    try {
      const eslint = new (loadESLint(fileName))({ cwd: dirname(fileName) });
      const [result] = await eslint.lintText(text, { filePath: fileName });
      diagnostics = (result?.messages ?? []).map(toDiagnostic);
    } catch (error) {
      const range = new vscode.Range(0, 0, 0, 0);
      const diagnostic = new vscode.Diagnostic(range, error.message, vscode.DiagnosticSeverity.Warning);
      diagnostic.source = 'ESLint';
      diagnostics = [diagnostic];
    }

    if (active && !document.isClosed && version === document.version) {
      collection.set(uri, diagnostics);
    }
  }

  context.subscriptions.push(
    { dispose() { active = false; } },
    collection,
    vscode.workspace.onDidOpenTextDocument(lint),
    vscode.workspace.onDidChangeTextDocument(({ document }) => lint(document)),
    vscode.workspace.onDidCloseTextDocument(document => collection.delete(document.uri)),
  );
  for (const document of vscode.workspace.textDocuments) void lint(document);
}

function loadESLint(fileName) {
  const requireFromProject = createRequire(fileName);
  let entry;
  try {
    entry = requireFromProject.resolve('eslint');
  } catch (error) {
    if (error.code !== 'MODULE_NOT_FOUND') throw error;
    throw new Error('Local ESLint is missing. Run npm ci in the project or install ESLint there.');
  }
  return requireFromProject(entry).ESLint;
}

function toDiagnostic(message) {
  const line = (message.line ?? 1) - 1;
  const column = (message.column ?? 1) - 1;
  const endLine = (message.endLine ?? line + 1) - 1;
  const endColumn = (message.endColumn ?? column + 1) - 1;
  const range = new vscode.Range(line, column, endLine, endColumn);
  const severity = message.severity === 2 ? vscode.DiagnosticSeverity.Error : vscode.DiagnosticSeverity.Warning;
  const diagnostic = new vscode.Diagnostic(range, message.message, severity);
  diagnostic.source = 'ESLint';
  diagnostic.code = message.ruleId ?? undefined;
  return diagnostic;
}

module.exports = { activate };
