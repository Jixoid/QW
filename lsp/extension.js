const vscode = require('vscode');
const { LanguageClient } = require('vscode-languageclient/node');

let client;

/**
 * Extension activation entry point
 */
function activate(context) {
  // LSP Client start
  client = createLanguageClient();
  client.start().catch((err) => {
    vscode.window.showErrorMessage(`QW Language Server did not start: ${err.message}`);
  });

  // Register Restart Command
  context.subscriptions.push(
    vscode.commands.registerCommand('qw.restartServer', async () => {
      await restartLanguageServer();
    })
  );
}

function createLanguageClient() {
  const config = vscode.workspace.getConfiguration('qw');
  const serverCommand = config.get('lsp.serverPath') || 'qw-lsp';

  const serverOptions = {
    command: serverCommand,
    args: [],
    options: {
      shell: false
    }
  };

  const clientOptions = {
    // The server itself asks for the files to watch.
    documentSelector: [{ scheme: 'file', language: 'qw' }]
  };

  return new LanguageClient(
    'qw-lsp',
    'QW Language Server',
    serverOptions,
    clientOptions
  );
}

async function restartLanguageServer() {
  if (client) {
    try {
      await client.stop();
    } catch (err) {
      console.error('Failed to stop QW Language Server:', err);
    }
    client = undefined;
  }

  client = createLanguageClient();
  await client.start();
  vscode.window.showInformationMessage('QW Language Server restarted.');
}

function deactivate() {
  if (!client) {
    return undefined;
  }
  return client.stop();
}

module.exports = {
  activate,
  deactivate
};
