import { createRouter, createWebHistory } from 'vue-router';
import type { RouteRecordRaw } from 'vue-router';
import { pageCatalog } from './page-catalog';

const views = import.meta.glob('./views/*Page.vue');
const routes: RouteRecordRaw[] = pageCatalog.map((page) => {
  const component = views[`./views/${page.view}.vue`];
  if (!component) throw new Error(`Missing product view: ${page.view}`);
  return {
    path: page.path,
    name: page.id,
    component,
    meta: { title: page.title, description: page.description, kind: page.kind },
  };
});

export const router = createRouter({
  history: createWebHistory(import.meta.env.BASE_URL),
  routes: [
    ...routes,
    { path: '/:pathMatch(.*)*', component: () => import('./views/NotFoundPage.vue') },
  ],
  scrollBehavior: () => ({ top: 0 }),
});

router.afterEach((to) => {
  document.title = typeof to.meta.title === 'string' ? to.meta.title : '页面未找到 · Picoli';
  const description = document.querySelector('meta[name="description"]');
  description?.setAttribute(
    'content',
    typeof to.meta.description === 'string' ? to.meta.description : 'Picoli 图片压缩工具。',
  );
});
