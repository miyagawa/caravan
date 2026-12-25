# bead: `bead add` with no project here or above starts one (PER-137), at a Git root or in
# an empty directory (no entries but .git; dotfiles count), never in $HOME. It writes the
# cpanfile and bead init's .gitignore lines, says which files it created, and removes them
# again when the add fails. In a project's subdirectory it adds to the project's cpanfile.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();

my $bead = Bead::XT::bead_bin();

subtest 'at a Git root: cpanfile and the missing .gitignore lines' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->write_file("app.pl", "1;\n");
    $app->write_file(".gitignore", "*.o\nlocal/");
    $app->cmd_ok($bead, "add", "Try::Tiny");
    like $app->stdout, qr/\ACreated cpanfile\nAdded \.bead\/ to \.gitignore\nAdding Try::Tiny to cpanfile\n/, "says what it created";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Try::Tiny';$/m;
    is $app->dir->child('.gitignore')->slurp, "*.o\nlocal/\n.bead/\n", "only .bead/ appended";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/Try-Tiny-/;

    # now a project: from a subdirectory, add goes to the root's cpanfile
    $app->dir->child('lib')->mkpath;
    $app->cmd("sh", "-c", "cd lib && exec $bead add Hash::MultiValue");
    is $app->exit_code, 0 or diag $app->stderr;
    unlike $app->stdout, qr/Created/, "nothing created";
    ok !$app->dir->child('lib/cpanfile')->exists, "no cpanfile in the subdirectory";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Hash::MultiValue';$/m;
};

subtest 'a failed add removes what it created' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->cmd($bead, "add", "No::Such::Module::Bead");
    isnt $app->exit_code, 0, "add fails";
    like $app->stdout, qr/Created cpanfile\nCreated \.gitignore with local\/ and \.bead\//;
    like $app->stderr, qr/Removed cpanfile, .*\.gitignore/;
    ok !$app->dir->child($_)->exists, "no $_ left" for qw(cpanfile .gitignore cpanfile.snapshot .bead);

    $app->write_file(".gitignore", "*.o\n");
    $app->cmd($bead, "add", "No::Such::Module::Bead");
    isnt $app->exit_code, 0, "add fails";
    is $app->dir->child('.gitignore')->slurp, "*.o\n", ".gitignore restored";
    ok !$app->dir->child('cpanfile')->exists, "no cpanfile left";
};

subtest 'an empty directory, without Git' => sub {
    my $app = cli();
    $app->cmd_ok($bead, "add", "Try::Tiny");
    like $app->stdout, qr/\ACreated cpanfile\nAdding/, "only the cpanfile";
    ok !$app->dir->child('.gitignore')->exists, "no .gitignore outside Git";
    like $app->dir->child('cpanfile')->slurp, qr/^requires 'Try::Tiny';$/m;
};

subtest 'not empty, not a Git root, or $HOME: points to bead init' => sub {
    my $app = cli();
    $app->write_file(".envrc", "\n");
    $app->cmd($bead, "add", "Try::Tiny");
    isnt $app->exit_code, 0, "a dotfile makes the directory non-empty";
    like $app->stderr, qr/needs a project.*Git root or in an empty directory.*bead init/s;
    ok !$app->dir->child('cpanfile')->exists;

    my $home = cli();
    $home->cmd_ok("git", "init", "-q", ".");
    $home->cmd("env", "HOME=" . $home->dir, $bead, "add", "Try::Tiny");
    isnt $home->exit_code, 0, "never in \$HOME, even at a Git root";
    ok !$home->dir->child('cpanfile')->exists;
    ok !$home->dir->child('.gitignore')->exists;
};

subtest 'bead init still makes an empty cpanfile' => sub {
    my $app = cli();
    $app->cmd_ok("git", "init", "-q", ".");
    $app->cmd_ok($bead, "init");
    like $app->stdout, qr/Created cpanfile\nCreated \.gitignore with local\/ and \.bead\//;
    unlike $app->dir->child('cpanfile')->slurp, qr/requires/;
    is $app->dir->child('.gitignore')->slurp, "local/\n.bead/\n";
};

done_testing;
