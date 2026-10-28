import { useEffect } from 'react';
import { Text } from 'react-native';
import { act, create } from 'react-test-renderer';
import { ComposerDock } from '../ComposerDock';

const probe = { mounts: 0, unmounts: 0 };
function Child() {
  useEffect(() => {
    probe.mounts += 1;
    return () => {
      probe.unmounts += 1;
    };
  }, []);
  return <Text>Send</Text>;
}
const tree = (hidden: boolean) => (
  <ComposerDock hidden={hidden}>
    <Child />
  </ComposerDock>
);

beforeEach(() => {
  probe.mounts = 0;
  probe.unmounts = 0;
});

describe('ComposerDock', () => {
  it('keeps its children mounted — and therefore their space — while hidden', () => {
    // Unmounting the composer during a selection would let the inverted message list grow downward by its height.
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(tree(false));
    });
    act(() => r.update(tree(true)));
    act(() => r.update(tree(false)));
    expect(probe).toEqual({ mounts: 1, unmounts: 0 });
  });

  it('is invisible, untouchable and hidden from screen readers only while hidden', () => {
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(tree(true));
    });
    const wrapper = () => r.root.findAll((n) => (n.type as unknown) === 'View')[0]!;
    expect(wrapper().props.pointerEvents).toBe('none');
    expect(wrapper().props.accessibilityElementsHidden).toBe(true);
    expect(wrapper().props.importantForAccessibility).toBe('no-hide-descendants');
    expect(JSON.stringify(wrapper().props.style)).toContain('"opacity":0');
    act(() => r.update(tree(false)));
    expect(wrapper().props.pointerEvents).toBe('auto');
    expect(wrapper().props.accessibilityElementsHidden).toBe(false);
    expect(wrapper().props.style).toBeUndefined();
  });
});
