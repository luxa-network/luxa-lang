const vscode = require('vscode');
const { spawn } = require('child_process');

const DEFAULT_COMPILER_ENDPOINT = 'https://compiler.luxaecosystem.xyz/api/compile';
const diagnostics = vscode.languages.createDiagnosticCollection('lx');
const diagnosticProcesses = new Map();
const diagnosticTimers = new Map();

// Token match regex: identifier, numeric, string, or symbol
const TOKEN_RE = /[A-Za-z_][A-Za-z0-9_]*|\d+(\.\d+)?|"(?:[^"\\]|\\.)*"|\S/;

let lastToast = 0;
function notifyError(message) {
    const now = Date.now();
    if (now - lastToast < 10000) return;
    lastToast = now;
    vscode.window.showErrorMessage(message);
}

let warnedMissingLuxac = false;

function warnMissingLuxac(luxacPath) {
    if (warnedMissingLuxac) return;
    warnedMissingLuxac = true;
    vscode.window.showWarningMessage(
        `Cannot find the luxac executable "${luxacPath}". Set lx.luxacPath to enable live diagnostics.`,
        'Open Settings'
    ).then(selection => {
        if (selection) {
            void vscode.commands.executeCommand('workbench.action.openSettings', 'lx.luxacPath');
        }
    });
}

function isLxDocument(document) {
    return document.languageId === 'lx' || document.fileName.endsWith('.lx') || document.fileName.endsWith('.luxa');
}

function byteColToChar(lineText, byteColumn) {
    const byteOffset = Math.max(0, Number(byteColumn) - 1);
    return Buffer.from(lineText, 'utf8').subarray(0, byteOffset).toString('utf8').length;
}

function codeEnd(line) {
    let inString = false;
    let end = line.length;
    for (let index = 0; index < line.length; index++) {
        const character = line[index];
        if (inString) {
            if (character === '\\') index++;
            else if (character === '"') inString = false;
        } else if (character === '"') {
            inString = true;
        } else if (character === '/' && line[index + 1] === '/') {
            end = index;
            break;
        }
    }
    while (end > 0 && /\s/.test(line[end - 1])) end--;
    return end;
}

function autoRange(document, lineIndex, startColumn, stage) {
    while (lineIndex > 0 && document.lineAt(lineIndex).text.trim() === '') lineIndex--;
    const lineText = document.lineAt(lineIndex).text;
    const trimmedEnd = codeEnd(lineText);
    const columnStart = startColumn > 0 ? byteColToChar(lineText, startColumn) : lineText.search(/\S|$/);
    const start = Math.min(columnStart, Math.max(trimmedEnd - 1, 0));

    let end = trimmedEnd;
    if (stage === 'parse') {
        const word = document.getWordRangeAtPosition(new vscode.Position(lineIndex, start), TOKEN_RE);
        end = word && word.end.line === lineIndex ? word.end.character : start + 1;
    }
    return new vscode.Range(lineIndex, start, lineIndex, Math.max(end, start + 1));
}

function toDiagnostic(document, item) {
    const start = item.start || item.range?.start || item.span?.start || {};
    const end = item.end || item.range?.end || item.span?.end || {};
    const startLine = Number(item.start_line ?? item.line ?? start.line);
    const startColumn = Number(item.start_column ?? item.column ?? start.column);

    if (!Number.isInteger(startLine) || !Number.isInteger(startColumn) || startLine < 0 || startColumn < 0) {
        throw new Error('Invalid luxac diagnostic: missing start position.');
    }

    const endLineRaw = item.end_line ?? end.line;
    const endColumnRaw = item.end_column ?? end.column;
    const hasEnd = endLineRaw !== undefined && endColumnRaw !== undefined;

    let range;
    if (startLine === 0) {
        const unknownLine = Math.max(0, Array.from({ length: document.lineCount }, (_, index) => index)
            .find(index => document.lineAt(index).text.trim().length > 0) ?? 0);
        range = autoRange(document, unknownLine, 0, item.stage);
    } else if (!hasEnd) {
        const lineIndex = Math.min(startLine - 1, document.lineCount - 1);
        range = autoRange(document, lineIndex, startColumn, item.stage);
    } else {
        const lineIndex = Math.min(startLine - 1, document.lineCount - 1);
        const lineText = document.lineAt(lineIndex).text;
        const startCharacter = byteColToChar(lineText, startColumn);
        const endLine = Number(endLineRaw);
        const endColumn = Number(endColumnRaw);

        if (!Number.isInteger(endLine) || !Number.isInteger(endColumn) || endLine < startLine || endColumn < 1) {
            throw new Error('Invalid luxac diagnostic: invalid end position.');
        }

        const endLineIndex = Math.min(endLine - 1, document.lineCount - 1);
        const endLineText = document.lineAt(endLineIndex).text;
        const endCharacter = byteColToChar(endLineText, endColumn);
        const startPosition = new vscode.Position(lineIndex, startCharacter);
        let endPosition = new vscode.Position(endLineIndex, endCharacter);

        if (endPosition.isBeforeOrEqual(startPosition)) {
            endPosition = new vscode.Position(lineIndex, Math.min(startCharacter + 1, lineText.length));
        }
        range = new vscode.Range(startPosition, endPosition);
    }

    const severity = String(item.severity || 'error').toLowerCase();
    const diagnosticSeverity = severity === 'warning'
        ? vscode.DiagnosticSeverity.Warning
        : severity === 'information' || severity === 'info'
            ? vscode.DiagnosticSeverity.Information
            : severity === 'hint'
                ? vscode.DiagnosticSeverity.Hint
                : vscode.DiagnosticSeverity.Error;

    const diagnostic = new vscode.Diagnostic(
        range,
        String(item.message || item.msg || 'luxac error'),
        diagnosticSeverity
    );
    diagnostic.source = 'luxac';
    const code = item.code !== undefined ? item.code : item.stage;
    if (code !== undefined) diagnostic.code = String(code);
    return diagnostic;
}

function cancelDiagnostics(uri) {
    const key = uri.toString();
    const timer = diagnosticTimers.get(key);
    if (timer) {
        clearTimeout(timer);
        diagnosticTimers.delete(key);
    }
    const running = diagnosticProcesses.get(key);
    if (running) {
        diagnosticProcesses.delete(key);
        clearTimeout(running.timer);
        running.child.kill();
    }
}

function run(document) {
    const uri = document.uri;
    const key = uri.toString();
    cancelDiagnostics(uri);
    if (!isLxDocument(document) || document.uri.scheme === 'output') {
        diagnostics.delete(uri);
        return;
    }

    const config = vscode.workspace.getConfiguration('lx');
    if (!config.get('diagnostics.enable', true)) {
        diagnostics.delete(uri);
        return;
    }

    const luxacPath = config.get('luxacPath', 'luxac');
    if (typeof luxacPath !== 'string' || !luxacPath.trim()) {
        notifyError('Invalid setting: lx.luxacPath must be a non-empty executable path.');
        return;
    }
    const child = spawn(luxacPath, ['-', '--diagnostics'], { stdio: ['pipe', 'pipe', 'pipe'] });
    const source = document.getText();
    const version = document.version;
    let stdout = '';
    let stderr = '';
    const running = { child, timer: undefined };
    diagnosticProcesses.set(key, running);

    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', chunk => { stdout += chunk; });
    child.stderr.on('data', chunk => { stderr += chunk; });
    running.timer = setTimeout(() => {
        if (diagnosticProcesses.get(key) !== running) return;
        diagnosticProcesses.delete(key);
        child.kill();
        notifyError('luxac did not respond within 5000 ms.');
    }, 5000);
    child.on('error', error => {
        if (diagnosticProcesses.get(key) !== running) return;
        diagnosticProcesses.delete(key);
        clearTimeout(running.timer);
        if (error.code === 'ENOENT') {
            warnMissingLuxac(luxacPath);
        } else {
            notifyError(`Unable to run luxac: ${error.message}`);
        }
    });
    child.on('close', (code, signal) => {
        if (diagnosticProcesses.get(key) !== running) return;
        diagnosticProcesses.delete(key);
        clearTimeout(running.timer);
        if (signal || (code !== 0 && code !== 1)) {
            notifyError(`luxac exited with ${signal ? `signal ${signal}` : `code ${code}`}${stderr.trim() ? `: ${stderr.trim()}` : '.'}`);
            return;
        }

        try {
            const result = JSON.parse(stdout);
            if (!Array.isArray(result)) throw new Error('luxac output is not a JSON array.');
            if (document.version === version) {
                diagnostics.set(uri, result.map(item => toDiagnostic(document, item)));
            }
        } catch (error) {
            notifyError(stderr.trim() || `Invalid luxac diagnostic output: ${error.message}`);
        }
    });
    child.stdin.on('error', error => {
        if (error.code !== 'EPIPE') {
            notifyError(`Unable to send the document to luxac: ${error.message}`);
        }
    });
    child.stdin.end(source);
}

function scheduleDiagnostics(document) {
    cancelDiagnostics(document.uri);
    if (!isLxDocument(document)) return;
    const config = vscode.workspace.getConfiguration('lx');
    if (!config.get('diagnostics.enable', true)) {
        diagnostics.delete(document.uri);
        return;
    }
    const timer = setTimeout(() => {
        diagnosticTimers.delete(document.uri.toString());
        run(document);
    }, Math.max(0, config.get('diagnostics.delay', 300)));
    diagnosticTimers.set(document.uri.toString(), timer);
}

/**
 * @param {vscode.ExtensionContext} context
 */
function activate(context) {
    context.subscriptions.push(diagnostics);

    for (const document of vscode.workspace.textDocuments) {
        if (isLxDocument(document)) run(document);
    }

    context.subscriptions.push(
        vscode.workspace.onDidOpenTextDocument(document => {
            if (isLxDocument(document)) run(document);
        }),
        vscode.workspace.onDidChangeTextDocument(event => scheduleDiagnostics(event.document)),
        vscode.workspace.onDidSaveTextDocument(document => {
            if (isLxDocument(document)) run(document);
        }),
        vscode.workspace.onDidCloseTextDocument(document => {
            cancelDiagnostics(document.uri);
            diagnostics.delete(document.uri);
        }),
        vscode.workspace.onDidChangeConfiguration(event => {
            if (!event.affectsConfiguration('lx')) return;
            warnedMissingLuxac = false;
            vscode.workspace.textDocuments.forEach(document => run(document));
        })
    );

    let disposable = vscode.commands.registerCommand('lx.compileContract', async function () {
        const editor = vscode.window.activeTextEditor;
        if (!editor) {
            vscode.window.showWarningMessage('No active file open to compile.');
            return;
        }

        const document = editor.document;
        const validExtensions = ['.lx', '.luxa'];
        const isLxFile = validExtensions.some(ext => document.fileName.endsWith(ext)) || document.languageId === 'lx';

        if (!isLxFile) {
            vscode.window.showWarningMessage('The active file is not an LX smart contract (.lx).');
            return;
        }

        const sourceCode = document.getText();
        if (!sourceCode.trim()) {
            vscode.window.showWarningMessage('The LX contract file is empty.');
            return;
        }

        const target = await vscode.window.showQuickPick(
            [
                { 
                    label: '$(server) CosmWasm (Rust)', 
                    description: 'Native luxa-1 network target (cw-storage-plus, CosmWasm std)', 
                    value: 'cosmwasm' 
                },
                { 
                    label: '$(symbol-interface) EVM (Solidity)', 
                    description: 'EVM compatibility target (^0.8.20, mapping, events)', 
                    value: 'solidity' 
                },
                { 
                    label: '$(split-horizontal) Both (Dual View)', 
                    description: 'Generate CosmWasm and Solidity in side-by-side tabs', 
                    value: 'both' 
                }
            ],
            { placeHolder: 'Select target architecture for LX compilation' }
        );

        if (!target) return;

        const config = vscode.workspace.getConfiguration('lx');
        const endpoint = (config.get('compilerEndpoint') || DEFAULT_COMPILER_ENDPOINT).trim();

        await vscode.window.withProgress(
            {
                location: vscode.ProgressLocation.Notification,
                title: 'Compiling LX contract via LX Compiler Service...',
                cancellable: false
            },
            async () => {
                try {
                    const response = await fetch(endpoint, {
                        method: 'POST',
                        headers: { 'Content-Type': 'application/json' },
                        body: JSON.stringify({
                            source: sourceCode,
                            code: sourceCode
                        })
                    });

                    // Read the JSON body even when the server responds with an error status.
                    const data = await response.json().catch(() => null);

                    if (!response.ok || !data || data.status !== 'success') {
                        const detail = Array.isArray(data?.detail)
                            ? data.detail.map(item => item.msg).join(', ')
                            : data?.detail;
                        const errorMsg = data?.message || data?.error || detail || `HTTP ${response.status}: ${response.statusText}`;
                        vscode.window.showErrorMessage(`Compilation error: ${errorMsg}`);
                        return;
                    }

                    if (target.value === 'cosmwasm' || target.value === 'both') {
                        const cosmDoc = await vscode.workspace.openTextDocument({
                            language: 'rust',
                            content: data.cosmwasm_code
                        });
                        await vscode.window.showTextDocument(cosmDoc, {
                            viewColumn: vscode.ViewColumn.Beside,
                            preview: true
                        });
                    }

                    if (target.value === 'solidity' || target.value === 'both') {
                        const solDoc = await vscode.workspace.openTextDocument({
                            language: 'solidity',
                            content: data.solidity_code
                        });
                        await vscode.window.showTextDocument(solDoc, {
                            viewColumn: target.value === 'both' ? vscode.ViewColumn.Three : vscode.ViewColumn.Beside,
                            preview: true
                        });
                    }

                    vscode.window.showInformationMessage('LX Smart Contract compiled successfully!');
                } catch (err) {
                    vscode.window.showErrorMessage(`Unable to reach cloud compiler: ${err.message}`);
                }
            }
        );
    });

    context.subscriptions.push(disposable);
}

function deactivate() {
    for (const timer of diagnosticTimers.values()) clearTimeout(timer);
    for (const running of diagnosticProcesses.values()) {
        clearTimeout(running.timer);
        running.child.kill();
    }
    diagnosticTimers.clear();
    diagnosticProcesses.clear();
    diagnostics.dispose();
}

module.exports = {
    activate,
    deactivate
};