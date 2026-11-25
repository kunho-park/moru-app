ItemEvents.rightClicked('minecraft:copper_ingot', event => {
  const customer = event.player;
  if (customer.crouching) customer.tell('Bring an iron chisel to the workshop.');
});
