# caravan: `caravan add` with no project here or above starts one (PER-137), at a Git root or in
# an empty directory (no entries but .git; dotfiles count), never in $HOME. It writes the
# cpanfile and caravan init's .gitignore lines, says which files it created, and removes them
# again when the add fails or is interrupted. In a project's subdirectory it adds to the project's cpanfile.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use POSIX ();
use Time::HiRes ();
use Path::Tiny ();


my $caravan = Caravan::Test::caravan_bin();

subtest 'at a Git root: cpanfile and the missing .gitignore lines' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->write_file("app.pl", "1;\n");
    $app->write_file(".gitignore", "*.o\nlocal/");
    $app->run_ok("add", "Try::Tiny");
    like $app->stderr, qr/\ACreated cpanfile\nAdded \.caravan\/ to \.gitignore\nAdding Try::Tiny to cpanfile\n/, "says what it created";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Try::Tiny';$/m;
    is $app->dir->child('.gitignore')->slurp, "*.o\nlocal/\n.caravan/\n", "only .caravan/ appended";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Try-Tiny-/;

    # now a project: from a subdirectory, add goes to the root's cpanfile
    $app->dir->child('lib')->mkpath;
    $app->cmd("sh", "-c", "cd lib && exec $caravan add Hash::MultiValue");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stderr, qr/Created/, "nothing created";
    ok !$app->dir->child('lib/cpanfile')->exists, "no cpanfile in the subdirectory";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Hash::MultiValue';$/m;
};

subtest 'a failed add removes what it created' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    # a dist that doesn't configure, outside the project (vendor/ would make it non-empty)
    my $tmp = Path::Tiny->tempdir;   # kept: the dir goes when this goes
    my $broken = $tmp->child('Caravan-Test-Broken-1');
    $broken->child('lib/Caravan/Test')->mkpath;
    $broken->child('Makefile.PL')->spew("die 'no';\n");
    $broken->child('lib/Caravan/Test/Broken.pm')->spew(qq{package Caravan::Test::Broken;\nour \$VERSION = "1";\n1;\n});
    $broken->child('META.json')->spew(qq({"name":"Caravan-Test-Broken","version":"1","meta-spec":{"version":2}}\n));
    $app->run("add", "Caravan::Test::Broken\@$broken");
    isnt $app->exit_code, 0, "add fails";
    like $app->stderr, qr/Created cpanfile\nCreated \.gitignore with local\/ and \.caravan\//;
    like $app->stderr, qr/Removed cpanfile, .*\.gitignore/;
    ok !$app->dir->child($_)->exists, "no $_ left" for qw(cpanfile .gitignore cpanfile.snapshot .caravan);

    $app->write_file(".gitignore", "*.o\n");
    $app->run("add", "Caravan::Test::Broken\@$broken");
    isnt $app->exit_code, 0, "add fails";
    is $app->dir->child('.gitignore')->slurp, "*.o\n", ".gitignore restored";
    ok !$app->dir->child('cpanfile')->exists, "no cpanfile left";

    # a name no index has is found out before anything's created
    $app->run("add", "No::Such::Module::Caravan");
    isnt $app->exit_code, 0, "add fails";
    is $app->stderr, "error: No::Such::Module::Caravan isn't on CPAN\n", "before it starts a project" or diag $app->stderr;
    is $app->dir->child('.gitignore')->slurp, "*.o\n";
};

# PER-189: Ctrl-C during the install takes the project back too, not only the cpanfile edit
subtest 'an interrupted add removes what it created' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->write_file(".gitignore", "*.o\n");
    my $started = $app->dir->child('.git/started');
    my $root = $app->dir->child('vendor/Caravan-Test-NewSlow-1');
    $root->child('lib/Caravan/Test')->mkpath;
    $root->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker;\nopen my \$fh, '>', '$started'; close \$fh; sleep 60;\nWriteMakefile(NAME => "Caravan::Test::NewSlow", VERSION_FROM => "lib/Caravan/Test/NewSlow.pm");\n});
    $root->child('lib/Caravan/Test/NewSlow.pm')->spew(qq{package Caravan::Test::NewSlow;\nour \$VERSION = "1";\n1;\n});
    $root->child('META.json')->spew(qq({"name":"Caravan-Test-NewSlow","version":"1","meta-spec":{"version":2},"provides":{"Caravan::Test::NewSlow":{"file":"lib/Caravan/Test/NewSlow.pm","version":"1"}}}\n));
    my %env = $app->_env;
    my $pid = fork // die;
    if (!$pid) {
        @ENV{keys %env} = values %env;
        chdir $app->dir or die;
        open STDOUT, '>', $app->dir->child('.git/out') or die;
        open STDERR, '>', $app->dir->child('.git/err') or die;
        exec $caravan, "add", "Caravan::Test::NewSlow@./vendor/Caravan-Test-NewSlow-1";
        POSIX::_exit(127);
    }
    my $deadline = time + 60;
    Time::HiRes::sleep(0.1) until -e $started || time > $deadline;
    ok -e $started, "the build started" or diag $app->dir->child('.git/err')->slurp;
    ok $app->dir->child('cpanfile')->exists, "the cpanfile exists meanwhile";
    kill 'INT', $pid;
    waitpid $pid, 0;
    is $? & 127, POSIX::SIGINT(), "caravan died of the SIGINT";
    ok !$app->dir->child($_)->exists, "no $_ left" for qw(cpanfile cpanfile.snapshot .caravan);
    is $app->dir->child('.gitignore')->slurp, "*.o\n", ".gitignore restored";
    my $err = $app->dir->child('.git/err')->slurp;
    like $err, qr/^! Removed cpanfile, \.caravan\/$/m, "says what it removed, on a line of its own" or diag $err;
    like $err, qr/^! Restored \.gitignore$/m;
    # the configure step the signal killed isn't reported as a failure (PER-189)
    unlike $err, qr/MYMETA|Configure failed|failed\. See|toolchain/, "nothing about the killed step" or diag $err;
};

subtest 'an empty directory, without Git' => sub {
    my $app = cli();
    $app->run_ok("add", "Try::Tiny");
    like $app->stderr, qr/\ACreated cpanfile\nAdding/, "only the cpanfile";
    ok !$app->dir->child('.gitignore')->exists, "no .gitignore outside Git";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Try::Tiny';$/m;
};

subtest 'not empty, not a Git root, or $HOME: points to caravan init' => sub {
    my $app = cli();
    $app->write_file(".envrc", "\n");
    $app->run("add", "Try::Tiny");
    isnt $app->exit_code, 0, "a dotfile makes the directory non-empty";
    like $app->stderr, qr/needs a project.*Git root or in an empty directory.*caravan init/s;
    ok !$app->dir->child('cpanfile')->exists;

    my $home = cli();
    $home->cmd_ok("git", "init", "-q", ".");
    $home->cmd("env", "HOME=" . $home->dir, $caravan, "add", "Try::Tiny");
    isnt $home->exit_code, 0, "never in \$HOME, even at a Git root";
    ok !$home->dir->child('cpanfile')->exists;
    ok !$home->dir->child('.gitignore')->exists;
};

subtest 'caravan init still makes an empty cpanfile' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->run_ok("init");
    like $app->stderr, qr/Created cpanfile\nCreated \.gitignore with local\/ and \.caravan\//;
    unlike $app->dir->child('cpanfile')->slurp, qr/requires/;
    is $app->dir->child('.gitignore')->slurp, "local/\n.caravan/\n";
};

subtest 'caravan init inside another project refuses, unless --force' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->run_ok("init");
    my $sub = $app->dir->child('sub/dir');
    $sub->mkpath;
    my $root = $app->dir->realpath;
    $app->cmd("sh", "-c", "cd sub/dir && exec $caravan init");
    isnt $app->exit_code, 0, "refused";
    is $app->stderr, "error: there's already a project at $root/cpanfile; pass --force to start a separate one here\n" or diag $app->stderr;
    ok !$sub->child('cpanfile')->exists, "no cpanfile";
    $app->cmd("sh", "-c", "cd sub/dir && exec $caravan init --force");
    is $app->exit_code, 0, "--force starts one" or diag $app->stderr;
    ok $sub->child('cpanfile')->exists;
};

done_testing;
