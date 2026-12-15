<script lang="ts">
	import { page } from '$app/state';
	import * as Alert from '#lib/components/ui/alert/index.js';
	import { errorText, pages } from '#lib/api.js';

	let title = $state('');
	let html = $state('');
	let error = $state('');

	$effect(() => {
		const slug = page.params.slug ?? '';
		pages.getPage({ slug }).then(
			(p) => {
				title = p.title;
				html = p.html;
				error = '';
			},
			(err) => (error = errorText(err))
		);
	});
</script>

<svelte:head><title>{title || 'mailgate'} · mailgate</title></svelte:head>

<main class="mx-auto max-w-2xl px-4 py-10">
	<p class="mb-6"><a class="text-sm text-muted-foreground hover:underline" href="/">mailgate</a></p>
	{#if error}
		<Alert.Root variant="destructive"><Alert.Description>{error}</Alert.Description></Alert.Root>
	{:else}
		<!-- The operator's own text from MAILGATE_PAGES_DIR, rendered without raw HTML. -->
		<article class="prose-page">{@html html}</article>
	{/if}
</main>
