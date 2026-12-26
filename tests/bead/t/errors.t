# bead: bead's own commands say why a project can't be resolved in one error, with
# who asked for what (bead carmel keeps Carmel's wording; see conflict.t)
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();

subtest 'conflict between the cpanfile and a dependency' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Test::Fatal';\nrequires 'Try::Tiny', '< 0.07';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: no version of Try::Tiny satisfies every requirement on it:\n  < 0\.07 +the cpanfile\n  >= 0\.07 +required by Test-Fatal-[\d.]+\n/m;
};

subtest '!= on a dist that two cpanfile requirements come from' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'URI';\nrequires 'URI::Escape';\n");
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "list");
    my ($v) = $app->stdout =~ /^URI \(([\d.]+)\)$/m or die $app->stdout;
    $app->cmd($bead, "add", "URI!=$v");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^ ~ URI \Q$v\E -> [\d.]+$/m, "an older release, for both" or diag $app->stderr;
};

subtest 'a git URL or a path as the module name' => sub {
    my $app = cli();
    my $url = "file://" . $app->dir->child('none/repo.git');
    $app->write_cpanfile("requires '$url';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: \Q$url\E is a git URL, not a module name\. Name the module and give the URL with git:\n  requires 'Your::Module', git => '\Q$url\E';$/m or diag $app->stderr;
    $app->write_cpanfile("requires '/none/Foo-1.0.tar.gz';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr{^error: /none/Foo-1\.0\.tar\.gz is a path or URL, not a module name\. Name the module and give the archive with url:\n  requires 'Your::Module', url => 'file:/none/Foo-1\.0\.tar\.gz';$}m or diag $app->stderr;
};

subtest 'a snapshot that does not parse' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    for my $text ("garbage line here\n", "", "<<<<<<< HEAD\n") {
        $app->write_file("cpanfile.snapshot", $text);
        $app->cmd($bead, "install");
        isnt $app->exit_code, 0;
        like $app->stderr, qr{cpanfile\.snapshot: Could not parse snapshot file: .*\nResolve any merge conflict in it, or restore it from Git \(git checkout -- cpanfile\.snapshot\)\. Without it, bead install picks every version again\.\n}, "how to get out of it" or diag $app->stderr;
    }
};

subtest 'no release in range' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '> 99';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^error: no release of Try::Tiny satisfies > 99 \(the latest is [\d.]+\)$/m;
    unlike $app->stderr, qr/build log|Can't find an artifact/;
};

subtest 'not on CPAN' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'No::Such::Module::Here';\n");
    $app->cmd($bead, "install");
    isnt $app->exit_code, 0;
    is $app->stderr, "error: No::Such::Module::Here isn't on CPAN\n";
};

done_testing;
