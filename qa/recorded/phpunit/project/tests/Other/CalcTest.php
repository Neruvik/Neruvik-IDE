<?php
namespace App\Tests\Other;
use PHPUnit\Framework\TestCase;
abstract class Base extends TestCase { public function testInherited(): void { self::assertSame(static::class, CalcTest::class); } }
trait Shared { public function testFromTrait(): void { self::assertTrue(false); } }
final class CalcTest extends Base { use Shared;
    public function testAdd(): void { self::assertTrue(true); }
    protected function setUp(): void { }
}
