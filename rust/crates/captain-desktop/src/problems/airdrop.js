// Opens macOS's AirDrop window with one file: osascript -l JavaScript airdrop.js <file>
// Exit codes: 0 shared or cancelled (macOS reports both the same way), 2 no AirDrop service,
// 3 the file cannot be shared, 4 sharing failed, 5 nobody answered in ten minutes.
ObjC.import('AppKit');
ObjC.import('stdlib'); // $.exit
function run(argv) {
  const app = $.NSApplication.sharedApplication;
  app.setActivationPolicy(1); // no Dock icon
  const items = $.NSArray.arrayWithObject($.NSURL.fileURLWithPath($(argv[0])));
  const service = $.NSSharingService.sharingServiceNamed($('com.apple.share.AirDrop.send'));
  if (service.isNil()) $.exit(2);
  if (!service.canPerformWithItems(items)) $.exit(3);
  let seen = false;
  const start = Date.now();
  ObjC.registerSubclass({
    name: 'CaptainAirDrop',
    protocols: ['NSSharingServiceDelegate'],
    methods: {
      'sharingService:didShareItems:': {
        types: ['void', ['id', 'id']],
        implementation: () => $.exit(0),
      },
      'sharingService:didFailToShareItems:error:': {
        types: ['void', ['id', 'id', 'id']],
        // 3072 is NSUserCancelledError.
        implementation: (_service, _items, error) => $.exit(error.code == 3072 ? 0 : 4),
      },
      'tick:': {
        types: ['void', ['id']],
        // The window can close without either callback; the process must not outlive it.
        implementation: () => {
          const windows = app.windows;
          let visible = false;
          for (let i = 0; i < windows.count; i++) {
            if (windows.objectAtIndex(i).isVisible) visible = true;
          }
          if (visible) seen = true;
          if (seen && !visible) $.exit(0);
          if (Date.now() - start > 600000) $.exit(5);
        },
      },
    },
  });
  const delegate = $.CaptainAirDrop.alloc.init;
  service.delegate = delegate;
  $.NSTimer.scheduledTimerWithTimeIntervalTargetSelectorUserInfoRepeats(
    0.5,
    delegate,
    'tick:',
    $(),
    true,
  );
  service.performWithItems(items);
  app.activateIgnoringOtherApps(true);
  app.run;
}
