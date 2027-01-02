<?php
namespace App\Tests\Unit;

use App\Calc;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\Attributes\Test;
use PHPUnit\Framework\Attributes\TestDox;
use PHPUnit\Framework\TestCase;

final class CalcTest extends TestCase
{
    public function testAdd(): void { self::assertSame(4, (new Calc())->add(2, 2)); }
    public function testAddMore(): void { echo "hello ##teamcity[x] <xml> \n"; self::assertSame(5, (new Calc())->add(2, 2), "sums | 'differ' [x]"); }
    public function testError(): void { (new Calc())->div(1, 0); }
    public function testSkipped(): void { self::markTestSkipped('no ext'); }
    public function testIncomplete(): void { self::markTestIncomplete('later'); }
    public function testRisky(): void { }
    public function testWarning(): void { $a = []; echo $a['x']; self::assertTrue(true); }
    public function testUserDeprecated(): void { trigger_error('old', E_USER_DEPRECATED); self::assertTrue(true); }
    /** @test */
    #[Test]
    public function it_works(): void { self::assertTrue(true); }

    /** @dataProvider sets */
    #[DataProvider('sets')]
    public function testSets(int $a, bool $ok): void { self::assertTrue($ok, "set $a"); }
    public static function sets(): array
    {
        return [[1, true], [2, false], 'named' => [3, true], 'with "quote" and \'single\'' => [4, false],
          'zażółć #1 @x' => [5, false], "new\nline" => [6, false], 'a.*b (x) [y] | /z/' => [7, false], 'a.*b' => [8, true], 'has::colons' => [9, false], ' with data set "x"' => [10, true], 'back\\slash' => [12, false]];
    }
}
