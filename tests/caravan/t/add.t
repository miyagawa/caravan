# caravan: `caravan add` / `caravan remove` edit the cpanfile's requires lines and install; a
# failed install restores the cpanfile.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';


# a dist that resolves and fails to build: an add that gets past the name checks, to the
# install, and fails there
sub failing_dist {
    my $dir = shift->child('failbuild');
    $dir->child('lib/Caravan')->mkpath;
    $dir->child('lib/Caravan/FailBuild.pm')->spew("package Caravan::FailBuild; our \$VERSION = '1.0'; 1;\n");
    $dir->child('Makefile.PL')->spew("die qq{this dist doesn't build\\n};\n");
    return "Caravan::FailBuild\@./failbuild";
}

subtest 'caravan add / remove' => sub {
    my $app = cli();
    my $run_ok = sub { $app->run_ok(@_) };
    my $run_fails = sub { $app->run(@_); isnt $app->exit_code, 0, "caravan @_ fails" };

    $run_fails->("add", "Hash::MultiValue~>= 0.10");
    like $app->stderr, qr/write the range right after the name: 'Hash::MultiValue>=0\.10'/;

    $run_ok->("add", "Try::Tiny", "Hash::MultiValue>=0.10", "File::pushd>=1.0,<2");
    my $cpanfile = $app->dir->child('cpanfile')->slurp;
    like $cpanfile, qr/^requires 'Try::Tiny';$/m;
    like $cpanfile, qr/^requires 'Hash::MultiValue', '0.10';$/m;
    like $cpanfile, qr/^requires 'File::pushd', '>= 1.0, < 2';$/m;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    $app->run_ok("exec", "perl", "-MHash::MultiValue", "-e", "print 'ok'");
    is $app->stdout, "ok";

    $run_ok->("add", "--test", "Test::Fatal");
    like $app->dir->child('cpanfile')->slurp, qr/on 'test' => sub \{\n    requires 'Test::Fatal';\n\};/;

    $run_ok->("remove", "Hash::MultiValue");
    unlike $app->dir->child('cpanfile')->slurp, qr/Hash::MultiValue/;
    unlike $app->dir->child('cpanfile.snapshot')->slurp, qr/Hash-MultiValue-/;

    my $before = $app->dir->child('cpanfile')->slurp;
    $run_fails->("add", failing_dist($app->dir));
    like $app->stderr, qr/^! Restored \S*cpanfile$/m, "the install failed, and the cpanfile was put back" or diag $app->stderr;
    is $app->dir->child('cpanfile')->slurp, $before, "cpanfile restored after a failed add";

    $run_fails->("remove", "Not::There");
    like $app->stderr, qr/Not::There isn't in/;
};

subtest 'a cpanfile that isn\'t UTF-8 (PER-116)' => sub {
    my $app = cli();
    my $run_ok = sub { $app->run_ok(@_) };
    my $run_fails = sub { $app->run(@_); isnt $app->exit_code, 0, "caravan @_ fails" };
    # Perl source needn't be UTF-8: a Latin-1 comment must survive an edit, byte for byte
    $app->dir->child('cpanfile')->spew_raw("# caf\xe9 dependencies\nrequires 'Try::Tiny';\n");
    $run_ok->("add", "Hash::MultiValue");
    is $app->dir->child('cpanfile')->slurp_raw, "# caf\xe9 dependencies\nrequires 'Try::Tiny';\nrequires 'Hash::MultiValue';\n";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Try-Tiny-/;

    my $before = $app->dir->child('cpanfile')->slurp_raw;
    $run_fails->("add", failing_dist($app->dir));
    like $app->stderr, qr/^! Restored /m or diag $app->stderr;
    is $app->dir->child('cpanfile')->slurp_raw, $before, "restored byte for byte";
};

done_testing;
