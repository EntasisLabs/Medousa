<script lang="ts">
  let { effects = $bindable(), disabled }: { effects?: string[]; disabled: boolean } = $props();

  const permissions = [
    { label: "Default", hint: "Use the workshop’s usual approval rules.", effects: ["external_read", "external_write", "external_side_effect"] },
    { label: "Read only", hint: "Only tools classified as reads can run.", effects: ["external_read"] },
    { label: "Ask before changes", hint: "Ask before running tools that can make changes.", effects: ["external_read", "external_write:ask", "external_side_effect:ask"] },
    { label: "Full access", hint: "Allow enabled tools in chat without MCP prompts, including purchases and deletions.", effects: ["external_read:allow", "external_write:allow", "external_side_effect:allow"] },
  ];

  const selected = $derived.by(() => {
    if (!effects) return 0;
    const current = effects.map((effect) => effect.toLowerCase());
    return permissions.findIndex((option) =>
      option.effects.length === current.length && option.effects.every((effect) => current.includes(effect)),
    );
  });
</script>

<fieldset {disabled}>
  <legend class="workshop-label mb-2">Server permissions</legend>
  {#if selected === -1}
    <p class="workshop-faint mb-2 text-xs">This server has custom permissions. Selecting a preset replaces them when you save.</p>
  {/if}
  <div class="grid gap-2 sm:grid-cols-2">
    {#each permissions as option, index (option.label)}
      <button
        type="button"
        class="settings-depth-card"
        class:settings-depth-card-active={selected === index}
        aria-pressed={selected === index}
        onclick={() => (effects = [...option.effects])}
      >
        <span class="block text-sm font-medium text-surface-100">{option.label}</span>
        <span class="workshop-faint mt-0.5 block text-xs leading-relaxed">{option.hint}</span>
      </button>
    {/each}
  </div>
</fieldset>
