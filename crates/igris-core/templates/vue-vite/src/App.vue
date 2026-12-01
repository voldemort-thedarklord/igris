<script setup>
import { ref } from "vue";

const count = ref(0);
</script>

<template>
  <main class="card">
    <h1>Igris Vue 3 + Vite</h1>
    <p>Reactive Composition API starter.</p>
    <button type="button" @click="count++">Count: {{ count }}</button>
  </main>
</template>
