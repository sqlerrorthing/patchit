package mix;

import com.llamalad7.mixinextras.injector.ModifyExpressionValue;
import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import com.llamalad7.mixinextras.injector.wrapoperation.WrapOperation;
import com.llamalad7.mixinextras.injector.v2.WrapWithCondition;
import com.llamalad7.mixinextras.injector.wrapmethod.WrapMethod;
import com.llamalad7.mixinextras.sugar.Cancellable;
import com.llamalad7.mixinextras.sugar.Local;
import com.llamalad7.mixinextras.sugar.ref.LocalIntRef;
import fm.Item;
import fm.Shop;
import org.spongepowered.asm.mixin.*;
import org.spongepowered.asm.mixin.injection.*;
import org.spongepowered.asm.mixin.injection.callback.*;

@Mixin(value = Shop.class, remap = false)
public abstract class ShopMixin {
    @Shadow public int hp;
    @Shadow @Final public StringBuilder log;
    @Shadow public abstract int price(int x);

    @Inject(method = "tick", at = @At("HEAD"), cancellable = true)
    private void onTick(int n, CallbackInfo ci) {
        log.append("F.head").append(n).append(';');
        if (n == 7) ci.cancel();
    }

    @Inject(method = "tick", at = @At("TAIL"))
    private void afterTick(int n, CallbackInfo ci) {
        log.append("F.tail;");
    }

    @Inject(method = "early", at = @At("HEAD"), cancellable = true)
    private void onEarly(int n, CallbackInfoReturnable<Integer> cir) {
        if (n == 7) cir.setReturnValue(70);
    }

    @Inject(method = "early", at = @At("RETURN"), cancellable = true)
    private void onEarlyReturn(int n, CallbackInfoReturnable<Integer> cir) {
        if (n == 8) cir.setReturnValue(cir.getReturnValue() + 50);
    }

    @Redirect(method = "redirected", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I"))
    private int redirPrice(Shop shop, int x, int arg) {
        return shop.price(x) + 5 + arg;
    }

    @WrapOperation(method = "wrapped", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I"))
    private int wrapPrice(Shop shop, int x, Operation<Integer> op) {
        return op.call(shop, x + 1) + 7;
    }

    @Redirect(method = "both", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I"))
    private int redirBoth(Shop shop, int x) {
        return shop.price(x) + 5;
    }

    @WrapOperation(method = "both", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I"))
    private int wrapBoth(Shop shop, int x, Operation<Integer> op) {
        return op.call(shop, x) * 2;
    }

    @Redirect(method = "twice", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I", ordinal = 0))
    private int redirFirst(Shop shop, int x) {
        return 1;
    }

    @Redirect(method = "readField", at = @At(value = "FIELD", target = "Lfm/Shop;hp:I", opcode = 180))
    private int redirGet(Shop shop) {
        return 40;
    }

    @Redirect(method = "writeField", at = @At(value = "FIELD", target = "Lfm/Shop;hp:I", opcode = 181))
    private void redirPut(Shop shop, int v) {
        shop.hp = v + 1;
    }

    @Redirect(method = "statics", at = @At(value = "INVOKE", target = "Lfm/Shop;tax(I)I"))
    private int redirStatic(int x) {
        return x + 200;
    }

    @Redirect(method = "made", at = @At(value = "NEW", target = "fm/Item"))
    private Item redirNew(String s) {
        return new Item(s + "R");
    }

    @WrapOperation(method = "madeWrapped", at = @At(value = "NEW", target = "fm/Item"))
    private Item wrapNew(String s, Operation<Item> op) {
        return op.call(s + "W");
    }

    @Inject(method = "constants", at = @At("HEAD"), cancellable = true)
    private void onConstants(int x, CallbackInfoReturnable<Integer> cir) {
        if (x == 7) cir.setReturnValue(-1);
    }

    @ModifyExpressionValue(method = "constants", at = @At(value = "CONSTANT", args = "intValue=3"))
    private int three(int v) {
        return v + 1;
    }

    /** @author t @reason t */
    @Overwrite
    public int overwritten(int x) {
        return price(x + 10) + 2;
    }

    @WrapMethod(method = "wrappedMethod")
    private int around(int x, Operation<Integer> op) {
        return op.call(x + 1) + 1000;
    }

    @WrapOperation(method = "locals", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I"))
    private int withLocal(Shop shop, int x, Operation<Integer> op, @Local(ordinal = 1) LocalIntRef sum) {
        sum.set(sum.get() + 100);
        return op.call(shop, x);
    }

    @ModifyArg(method = "conditional", at = @At(value = "INVOKE", target = "Lfm/Shop;writeField(I)V", ordinal = 0))
    private int arg(int v) {
        return v + 30;
    }

    @WrapWithCondition(method = "conditional", at = @At(value = "INVOKE", target = "Lfm/Shop;writeField(I)V", ordinal = 1))
    private boolean cond(Shop shop, int v) {
        return v > 5;
    }

    @Redirect(method = "isText", at = @At(value = "CONSTANT", args = "classValue=java/lang/String"))
    private boolean instance(Object o, Class<?> c) {
        return o == null || c.isInstance(o);
    }

    @WrapOperation(method = "cancellable", at = @At(value = "INVOKE", target = "Lfm/Shop;price(I)I"))
    private int orCancel(Shop shop, int x, Operation<Integer> op, @Cancellable CallbackInfoReturnable<Integer> cir) {
        if (x == 7) cir.setReturnValue(-7);
        return op.call(shop, x);
    }
}
