// Open a fresh local /image/ page, then: playwright-cli run-code --filename=tests/controls.browser.js
// eslint-disable-next-line @typescript-eslint/no-unused-vars -- Playwright CLI evaluates the function.
async function checkControls(page) {
  if (!['127.0.0.1', 'localhost'].includes(new URL(page.url()).hostname))
    throw new Error('Use the local preview');
  page.setDefaultTimeout(5000);
  await page.setViewportSize({ width: 1280, height: 850 });
  const visible = (selector) => page.locator(selector).waitFor();

  async function checkSettings() {
    const strength = page.locator('#strength');
    await strength.scrollIntoViewIfNeeded();
    await strength.press('End');
    await visible('#strength[aria-valuenow="100"]');
    const track = await strength.locator('..').boundingBox();
    const y = track.y + track.height / 2;
    await page.mouse.move(track.x + track.width * 0.99, y);
    await page.mouse.down();
    await page.mouse.move(track.x + track.width * 0.39, y, { steps: 5 });
    await page.mouse.up();
    await visible('#strength[aria-valuenow="39"]');
    await page.locator('#reset-strength').click();
    await visible('#strength[aria-valuenow="50"]');
    const preserve = page.getByRole('radio', { name: '保持原格式' });
    await preserve.press('ArrowRight');
    await page.getByRole('radio', { name: /自动择优/, checked: true }).waitFor();
    await preserve.click();
  }

  await checkSettings();
  await page.locator('#file-input').setInputFiles('scripts/fixtures/photo-noise.jpg');
  await page.locator('#start').click();
  await visible('#compare');
  await page.locator('#compare').press('ArrowRight');
  await visible('#compare[aria-valuenow="51"]');
  const original = await page.locator('#original-image').elementHandle();
  const result = await page.locator('#result-image').getAttribute('src');

  async function expand() {
    await page.locator('#expand-preview').click();
    await page.getByRole('dialog', { name: '放大对比' }).waitFor();
    await visible('#close-preview:focus');
    await visible('.preview-dialog #compare[aria-valuenow="51"]');
    if (!(await original.evaluate((el) => el.closest('[role="dialog"]') !== null)))
      throw new Error('Preview cloned the original image');
  }
  async function checkRestored() {
    await visible('#expand-preview:focus');
    await visible('#preview-home #original-image');
    if ((await page.locator('#result-image').getAttribute('src')) !== result)
      throw new Error('Preview replaced the result URL');
  }

  await expand();
  for (let i = 0; i < 7; i++) {
    await page.keyboard.press('Tab');
    await visible('[role="dialog"] :focus');
  }
  await page.keyboard.press('Escape');
  await checkRestored();
  await expand();
  await page.mouse.move(150, 60);
  await page.mouse.down();
  await page.mouse.move(4, 4);
  await page.mouse.up();
  await visible('.preview-dialog');
  await page.mouse.click(5, 5);
  await checkRestored();
  await expand();
  await page.locator('#close-preview').click();
  await checkRestored();
  await expand();
  // Simulate removal of the selected item while the modal blocks user input.
  await page.locator('#clear').evaluate((button) => button.click());
  await visible('#drop-zone:focus');
  await page.locator('.preview-dialog').waitFor({ state: 'detached' });
  return 'Controls and preview dialog passed';
}
