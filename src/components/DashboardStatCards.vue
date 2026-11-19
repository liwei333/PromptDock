<script setup lang="ts">
import type { DashboardStats } from "@/types/prompt";

const props = defineProps<{ stats: DashboardStats }>();
</script>

<template>
  <section class="dashboard-stat-grid" aria-label="提示词概览">
    <article data-test="stat-total">
      <div>
        <small>总提示词</small><strong>{{ stats.total }}</strong>
      </div>
    </article>
    <article data-test="stat-today">
      <div>
        <small>今日复制次数</small><strong>{{ stats.todayCopies }}</strong>
      </div>
    </article>
    <article data-test="stat-favorites">
      <div>
        <small>收藏</small><strong>{{ stats.favorites }}</strong>
      </div>
    </article>
    <article data-test="stat-pinned">
      <div>
        <small>置顶</small>
        <strong :aria-label="`置顶容量 ${stats.pinned}/5`"
          >{{ stats.pinned }}/5</strong
        >
      </div>
    </article>
  </section>
</template>
