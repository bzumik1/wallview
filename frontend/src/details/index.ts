import { WallViewClimateDetail } from "./climate";
import { WallViewCoverDetail } from "./cover";
import { WallViewDimmerDetail } from "./dimmer";
import { WallViewListDetail } from "./list";
import { WallViewLockDetail } from "./lock";
import { WallViewMediaDetail } from "./media";
import { WallViewRoomsDetail } from "./rooms";

const define = (tag: string, element: CustomElementConstructor): void => {
  if (!customElements.get(tag)) customElements.define(tag, element);
};

define("wallview-dimmer-impl", WallViewDimmerDetail);
define("wallview-cover-impl", WallViewCoverDetail);
define("wallview-climate-impl", WallViewClimateDetail);
define("wallview-media-impl", WallViewMediaDetail);
define("wallview-lock-impl", WallViewLockDetail);
define("wallview-list-impl", WallViewListDetail);
define("wallview-rooms-impl", WallViewRoomsDetail);
