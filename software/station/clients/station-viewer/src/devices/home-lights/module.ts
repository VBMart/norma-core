import { customLive } from '@/devices/live';

export default customLive({
  id: 'home-lights',
  label: 'Home Lights',
  order: 32,
  slot: 'summary',
  loadView: () => import('./ui/HomeLightsLiveView'),
  select: (frame) => {
    if (!frame.homeLightsRx) {
      return [];
    }

    return [{
      key: frame.homeLightsRx.queueId,
      props: {
        rx: frame.homeLightsRx.data,
      },
    }];
  },
});
