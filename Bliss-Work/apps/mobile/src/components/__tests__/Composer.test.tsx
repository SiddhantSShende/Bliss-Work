import { act, create } from 'react-test-renderer';
import { Composer } from '../Composer';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../EmojiPickerPanel', () => ({ EmojiPickerPanel: () => null }));
jest.mock('../Modal', () => ({ Modal: () => null }));

function render(over: Partial<Parameters<typeof Composer>[0]> = {}) {
  const onSend = jest.fn();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<Composer value="" onChangeText={jest.fn()} onSend={onSend} attachAvailable {...over} />);
  });
  const send = r.root.findAll((n) => n.props.accessibilityLabel === 'Send' && typeof n.props.onPress === 'function')[0]!;
  return { r, onSend, send };
}

describe('Composer Send', () => {
  it('is disabled with nothing to send', () => {
    expect(render().send.props.disabled).toBe(true);
    expect(render({ value: '   ' }).send.props.disabled).toBe(true);
  });
  it('is enabled with text', () => {
    expect(render({ value: 'hi' }).send.props.disabled).toBe(false);
  });
  it('is enabled with only an attachment waiting (no text needed) — the attachment goes out when Send is pressed', () => {
    const { send, onSend } = render({ hasAttachments: true });
    expect(send.props.disabled).toBe(false);
    act(() => send.props.onPress());
    expect(onSend).toHaveBeenCalledTimes(1);
  });
  it('is disabled while a send is in progress, so a second press cannot send twice', () => {
    expect(render({ value: 'hi', hasAttachments: true, sending: true }).send.props.disabled).toBe(true);
  });
  it('shows a spinner instead of the arrow while sending', () => {
    const idle = render({ value: 'hi' }).r.root.findAllByType('ActivityIndicator' as never);
    const busy = render({ value: 'hi', sending: true }).r.root.findAllByType('ActivityIndicator' as never);
    expect(idle).toHaveLength(0);
    expect(busy.length).toBeGreaterThan(0);
  });
});
