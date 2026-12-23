# copper: `carmel add` / `carmel remove` (also `copper add` / `copper remove`) edit the
# cpanfile's requires lines and install; a failed install restores the cpanfile.
use strict;
use Test::More;
use Copper::XT::CLI 'carmel';

subtest 'carmel add / remove' => sub {
    my $app = cli();

    $app->run_fails("add", "Hash::MultiValue~>= 0.10");
    like $app->stderr, qr/write the range right after the name: 'Hash::MultiValue>=0\.10'/;

    $app->run_ok("add", "Try::Tiny", "Hash::MultiValue>=0.10", "File::pushd>=1.0,<2");
    my $cpanfile = $app->dir->child('cpanfile')->slurp;
    like $cpanfile, qr/^requires 'Try::Tiny';$/m;
    like $cpanfile, qr/^requires 'Hash::MultiValue', '0.10';$/m;
    like $cpanfile, qr/^requires 'File::pushd', '>= 1.0, < 2';$/m;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    $app->run_ok("exec", "perl", "-MHash::MultiValue", "-e", "print 'ok'");
    is $app->stdout, "ok";

    $app->run_ok("add", "--test", "Test::Fatal");
    like $app->dir->child('cpanfile')->slurp, qr/on 'test' => sub \{\n    requires 'Test::Fatal';\n\};/;

    $app->run_ok("remove", "Hash::MultiValue");
    unlike $app->dir->child('cpanfile')->slurp, qr/Hash::MultiValue/;
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    my $before = $app->dir->child('cpanfile')->slurp;
    $app->run_fails("add", "No::Such::Module::Copper");
    is $app->dir->child('cpanfile')->slurp, $before, "cpanfile restored after a failed add";

    $app->run_fails("remove", "Not::There");
    like $app->stderr, qr/Not::There isn't in/;
};

done_testing;
