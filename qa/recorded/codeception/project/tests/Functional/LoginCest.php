<?php

namespace Tests\Functional;

use Codeception\Example;
use Tests\FunctionalTester;

class LoginCest
{
    public function _before(FunctionalTester $I): void
    {
    }

    public function tryLogin(FunctionalTester $I): void
    {
        $I->assertTrue(true);
    }

    public function tryWrongPassword(FunctionalTester $I): void
    {
        $I->assertSame('in', 'out');
    }

    /**
     * @example ["ann", 1]
     * @example ["bob", 2]
     */
    public function tryUsers(FunctionalTester $I, Example $example): void
    {
        $I->assertSame(1, $example[1]);
    }

    /** @dataProvider roles */
    public function tryRoles(FunctionalTester $I, Example $example): void
    {
        $I->assertNotEmpty($example[0]);
    }

    protected function roles(): array
    {
        return ['the admin' => ['admin'], 'nobody' => ['']];
    }

    /** @skip nothing to see */
    public function trySkipped(FunctionalTester $I): void
    {
    }

    /** @env staging */
    public function tryOnStaging(FunctionalTester $I): void
    {
    }
}
