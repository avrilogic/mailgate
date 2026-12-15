<script lang="ts">
	// Theme and brightness, kept in this browser.
	import { setMode, setTheme, theme, userPrefersMode } from 'mode-watcher';
	import * as Card from '#lib/components/ui/card/index.js';
	import * as ToggleGroup from '#lib/components/ui/toggle-group/index.js';
	import { defaultTheme, themes } from '#lib/themes.js';

	const modes = [
		{ id: 'light', name: 'Light' },
		{ id: 'dark', name: 'Dark' },
		{ id: 'system', name: 'Like the system' }
	] as const;
	const current = $derived(theme.current || defaultTheme);
</script>

<Card.Root>
	<Card.Header>
		<Card.Title>Appearance</Card.Title>
		<Card.Description>Kept in this browser. The sun and moon at the top switch between light and dark.</Card.Description>
	</Card.Header>
	<Card.Content class="grid gap-5">
		<div class="grid gap-2">
			<span class="text-sm font-medium">Theme</span>
			<div class="grid grid-cols-2 gap-2 sm:grid-cols-3">
				{#each themes as t (t.id)}
					<button
						type="button"
						data-theme={t.id}
						aria-pressed={current === t.id}
						onclick={() => setTheme(t.id)}
						class="flex items-center gap-2 rounded-md border bg-background p-2 text-left text-sm text-foreground outline-none focus-visible:ring-3 focus-visible:ring-ring/50 aria-pressed:border-primary aria-pressed:ring-1 aria-pressed:ring-primary"
					>
						<span class="flex shrink-0 overflow-hidden rounded-sm border" aria-hidden="true">
							<span class="size-4 bg-primary"></span><span class="size-4 bg-stamp"></span><span class="size-4 bg-muted"></span>
						</span>
						{t.name}
					</button>
				{/each}
			</div>
		</div>
		<div class="grid gap-2">
			<span class="text-sm font-medium" id="brightness">Brightness</span>
			<ToggleGroup.Root
				type="single"
				variant="outline"
				aria-labelledby="brightness"
				value={userPrefersMode.current}
				onValueChange={(v) => v && setMode(v as (typeof modes)[number]['id'])}
				class="justify-start"
			>
				{#each modes as m (m.id)}
					<ToggleGroup.Item value={m.id}>{m.name}</ToggleGroup.Item>
				{/each}
			</ToggleGroup.Root>
		</div>
		<a href="/themes" class="text-sm text-muted-foreground underline">All components in each theme</a>
	</Card.Content>
</Card.Root>
