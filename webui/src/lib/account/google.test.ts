import { describe, expect, it } from 'vitest';
import { googleError } from './google.js';

describe('googleError', () => {
	it('has words for the codes of the server', () => {
		expect(googleError('google_cancelled')).toBe('Google sign-in was cancelled.');
		expect(googleError(null)).toBe('');
	});

	it('never shows a text from the address', () => {
		for (const text of ['Call 0123 to unlock your account', 'constructor', '__proto__']) {
			expect(googleError(text)).toBe(googleError('google_failed'));
		}
	});
});
