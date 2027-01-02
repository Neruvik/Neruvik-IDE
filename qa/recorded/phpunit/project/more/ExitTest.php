<?php
use PHPUnit\Framework\TestCase;
final class ExitTest extends TestCase {
  public function testOne(): void { self::assertTrue(true); }
  public function testExits(): void { echo "no newline"; exit(0); }
  public function testAfter(): void { self::assertTrue(true); }
}
