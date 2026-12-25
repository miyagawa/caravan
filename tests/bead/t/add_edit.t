# bead: `bead add` and `bead remove` edit one statement of the cpanfile, never one inside a
# feature or other block it wasn't meant for (PER-151); the arguments are checked before
# anything is written; and an interrupted add puts the cpanfile back.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use POSIX ();
use Time::HiRes ();

my $bead = Bead::Test::bead_bin();

sub dist {
    my ($app, $module, $makefile_pl_code) = @_;
    (my $name = $module) =~ s/::/-/g;
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    my $root = $app->dir->child("vendor/$name-1");
    $root->child($path)->parent->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker;\n} . ($makefile_pl_code // '') . qq{WriteMakefile(NAME => "$module", VERSION_FROM => "$path");\n});
    $root->child($path)->spew(qq{package $module;\nour \$VERSION = "1";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"$name","version":"1","meta-spec":{"version":2},"provides":{"$module":{"file":"$path","version":"1"}}}\n));
    "./vendor/$name-1";
}

subtest 'a top-level add after a feature block is top-level' => sub {
    my $app = cli();
    dist($app, $_) for qw(Bead::Test::EdOpt Bead::Test::EdTop);
    $app->write_cpanfile("feature 'opt' => sub {\n    requires 'Bead::Test::EdOpt', url => 'file:vendor/Bead-Test-EdOpt-1';\n};\n");
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "add", "./vendor/Bead-Test-EdTop-1");
    is $app->dir->child('cpanfile')->slurp,
      "requires 'Bead::Test::EdTop', url => 'file:vendor/Bead-Test-EdTop-1';\nfeature 'opt' => sub {\n    requires 'Bead::Test::EdOpt', url => 'file:vendor/Bead-Test-EdOpt-1';\n};\n",
      "not inside the feature";
    $app->cmd_ok($bead, "exec", "perl", "-MBead::Test::EdTop", "-e", 'print $Bead::Test::EdTop::VERSION');
    is $app->stdout, "1", "and loadable";
};

subtest 'remove takes one statement of a line' => sub {
    my $app = cli();
    dist($app, $_) for qw(Bead::Test::EdA Bead::Test::EdB);
    $app->write_cpanfile("requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1'; requires 'Bead::Test::EdB', url => 'file:vendor/Bead-Test-EdB-1';\n");
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "remove", "Bead::Test::EdB");
    is $app->dir->child('cpanfile')->slurp, "requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1';\n";
    $app->cmd_ok($bead, "exec", "perl", "-MBead::Test::EdA", "-e", 'print 1');
};

# PER-189: recommends and suggests go too, in every phase
subtest 'remove drops recommends and suggests' => sub {
    my $app = cli();
    dist($app, $_) for qw(Bead::Test::EdA Bead::Test::EdB);
    $app->write_cpanfile(<<'CF');
requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1';
requires 'Bead::Test::EdB', url => 'file:vendor/Bead-Test-EdB-1';
recommends 'Bead::Test::EdB';
on test => sub {
    suggests 'Bead::Test::EdB';
};
CF
    $app->cmd_ok($bead, "install");
    $app->cmd_ok($bead, "remove", "Bead::Test::EdB");
    is $app->dir->child('cpanfile')->slurp, "requires 'Bead::Test::EdA', url => 'file:vendor/Bead-Test-EdA-1';\non test => sub {\n};\n";
};

subtest 'arguments are checked before a project is started' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->cmd_ok($bead, "add", "--test", "--help");
    like $app->stdout, qr/bead add/, "the help";
    ok !$app->dir->child($_)->exists, "no $_" for qw(cpanfile .gitignore);

    for my $bad ('Plack@', 'Plack>=abc', 'Moose>=2,<1', '--bogus', '--phase=nope Foo') {
        $app->cmd($bead, "add", split / /, $bad);
        isnt $app->exit_code, 0, "$bad fails";
        unlike $app->stdout, qr/Created|Adding/, "$bad: nothing created or added";
        unlike $app->stderr, qr/Restored|Removed/;
        ok !$app->dir->child('cpanfile')->exists, "$bad: no cpanfile";
    }
    like $app->stderr, qr/--phase is runtime, test/;
    $app->cmd($bead, "add", "--bogus", "Foo");
    like $app->stderr, qr/Unknown option: --bogus/;

    # in a project too: a bad range is refused before the cpanfile changes
    $app->write_cpanfile("requires 'Try::Tiny';\n");
    $app->cmd($bead, "add", "Moose>=2,<1");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/minimum 2 exceeds maximum 1/;
    unlike $app->stdout . $app->stderr, qr/Adding|Restored/;
};

subtest 'Ctrl-C during the install restores the cpanfile' => sub {
    my $app = cli();
    my $started = $app->dir->child('started');
    dist($app, 'Bead::Test::EdSlow', "open my \$fh, '>', '$started'; close \$fh; sleep 60;\n");
    $app->write_cpanfile("# deps\n");
    my %env = $app->_env;
    my $pid = fork // die;
    if (!$pid) {
        @ENV{keys %env} = values %env;
        chdir $app->dir or die;
        open STDOUT, '>', $app->dir->child('out') or die;
        open STDERR, '>', $app->dir->child('err') or die;
        exec $bead, "add", "./vendor/Bead-Test-EdSlow-1";
        POSIX::_exit(127);
    }
    my $deadline = time + 60;
    Time::HiRes::sleep(0.1) until -e $started || time > $deadline;
    ok -e $started, "the build started" or diag $app->dir->child('err')->slurp;
    like $app->dir->child('cpanfile')->slurp, qr/EdSlow/, "the cpanfile has it meanwhile";
    kill 'INT', $pid;
    waitpid $pid, 0;
    is $? & 127, POSIX::SIGINT(), "bead died of the SIGINT";
    is $app->dir->child('cpanfile')->slurp, "# deps\n", "the cpanfile is as it was";
    like $app->dir->child('err')->slurp, qr/! Restored .*cpanfile/;
};

done_testing;
