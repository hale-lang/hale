import { defineConfig } from '@playwright/test';
import base from './playwright.config.mjs';

// The screenshots (`screenshots.mjs`): the shots file alone, never part of
// `npm test`, with the specs' browser and fixture.
export default defineConfig({
  ...base,
  testMatch: '**/screenshots.shots.mjs',
  timeout: 180_000,
  outputDir: process.env.HALE_FACE_SHOTS_DIR ? process.env.HALE_FACE_SHOTS_DIR + '/.playwright' : '../test-results',
});
