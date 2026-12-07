<template>
  <AppShell v-if="isStandaloneRoute">
    <AiWorkflowPanel />
  </AppShell>
  <AiWorkflowPanel v-else />
</template>

<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vue-router'

import AppShell from '@/components/AppShell.vue'
import AiWorkflowPanel from '@/components/AiWorkflowPanel.vue'

const route = useRoute()
const isStandaloneRoute = computed(() => route.name === 'ai-workflow')
</script>
