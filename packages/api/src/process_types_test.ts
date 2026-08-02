import { KillTreeResult, ProcessHandle, ProcessListResult, OperationResult, kill, killTree, list, spawn } from './process';

const handle: Promise<{ ok: ProcessHandle }> = spawn({ program: 'worker' });
const processes: Promise<ProcessListResult> = list();
const killed: Promise<OperationResult> = kill('00000000-0000-0000-0000-000000000000');
const tree: Promise<KillTreeResult> = killTree('00000000-0000-0000-0000-000000000000');

void handle;
void processes;
void killed;
void tree;
