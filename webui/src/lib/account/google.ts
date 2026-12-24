/**
 * What the server says in ?error= after a Google sign-in. It sends a code; a
 * text in the address is never shown, or every link could put words on the
 * sign-in page.
 */
const words: Record<string, string> = {
	google_offline: 'Google cannot be reached right now; try again later.',
	google_expired: 'The Google sign-in expired; start it again.',
	google_cancelled: 'Google sign-in was cancelled.',
	google_refused: 'Google did not confirm the sign-in; try again.',
	google_signed_out: 'Sign in first, then link your Google account.',
	google_unknown: 'No account is linked to this Google login. Sign in with your password and link it, or use an invitation.',
	google_exists: 'There is already an account for this e-mail address. Sign in with your password, then link Google on the account page.',
	google_taken: 'A Google account is already linked; unlink it first, or this Google account belongs to somebody else.',
	google_invitation: 'This invitation is not valid any more; ask for a new one.',
	google_other_address: 'This invitation is for another e-mail address.',
	google_disabled: 'This account is disabled; ask the administrator of this mailgate.',
	google_failed: 'Signing in with Google failed; try again later.'
};

export function googleError(code: string | null): string {
	if (!code) return '';
	return (Object.hasOwn(words, code) && words[code]) || words.google_failed!;
}
