<script lang="ts">
	import { onMount } from 'svelte';
	import { pages } from '#lib/api.js';
	import type { PageLink } from '#lib/gen/mailgate/v1/page_pb.js';

	let links = $state<PageLink[]>([]);
	onMount(() => {
		pages.listPages({}).then(
			(r) => (links = r.pages),
			() => {}
		);
	});
</script>

{#if links.length}
	<footer class="mx-auto flex max-w-5xl flex-wrap justify-center gap-4 px-4 py-6 text-sm text-muted-foreground">
		{#each links as l (l.slug)}
			<a class="hover:underline" href="/legal/{l.slug}">{l.title}</a>
		{/each}
	</footer>
{/if}
