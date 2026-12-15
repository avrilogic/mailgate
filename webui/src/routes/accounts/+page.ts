import { redirect } from '@sveltejs/kit';

// Accounts moved into the admin area.
export function load() {
	redirect(307, '/admin/accounts');
}
