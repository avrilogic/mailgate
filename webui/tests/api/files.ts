// Files for uploads, and the tickets an agent gets for them.
import { createHash, randomBytes } from 'node:crypto';
import type { Agent } from './world.js';

export const MB = 1 << 20;

export const sha256 = (data: Uint8Array) => createHash('sha256').update(data).digest('hex');

/** So many random bytes, and their checksum. */
export function blob(size: number): { data: Uint8Array<ArrayBuffer>; sum: string } {
	const data = new Uint8Array(randomBytes(size));
	return { data, sum: sha256(data) };
}

/** Asks for a one-time upload. The token stands only behind the # of the address. */
export async function ticket(agent: Agent, args: Record<string, unknown>) {
	const { upload_id, curl, browser_url, max_bytes } = await agent.tool('create_upload', args);
	const token = String(browser_url).split('#')[1]!;
	if (!token) throw new Error(`no token in ${browser_url}`);
	return { id: upload_id as string, token, curl: curl as string, page: browser_url as string, most: max_bytes as number };
}
