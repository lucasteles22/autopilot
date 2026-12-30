# Plano — campo telefone

### Tarefa 1: Migração e validação no modelo
**Files:** Create `db/migrate/20260923000000_add_telefone_to_profissionais.rb`; Modify `app/models/profissional.rb`; Test `spec/models/profissional_spec.rb`
- Passo 1: escrever o teste que falha
```ruby
it "rejeita profissional sem telefone" do
  expect(Profissional.new(nome: "A", email: "a@b.c")).not_to be_valid
end
it "rejeita telefone com 9 dígitos" do
  expect(Profissional.new(nome: "A", email: "a@b.c", telefone: "123456789")).not_to be_valid
end
it "aceita telefone com 11 dígitos" do
  expect(Profissional.new(nome: "A", email: "a@b.c", telefone: "11987654321")).to be_valid
end
it "aceita telefone com 10 dígitos" do
  expect(Profissional.new(nome: "A", email: "a@b.c", telefone: "1187654321")).to be_valid
end
```
- Passo 2: rodar `bundle exec rspec spec/models/profissional_spec.rb` — espera FALHA
- Passo 3: a tabela `profissionais` já tem registros (o formulário já coleta
  nome e e-mail hoje) e não existe telefone real para preencher retroativamente
  — qualquer backfill teria que inventar um valor, e um valor inventado que
  passe no formato apareceria na Tarefa 2 como se fosse um telefone de verdade
  na página de perfil de gente que nunca informou nenhum. Por isso a issue é
  lida ao pé da letra: ela fala em "cadastrar", não em profissionais já
  cadastrados. Uma única migração, reversível por padrão (`change` simples,
  sem SQL bruto, sem backfill):
  ```ruby
  add_column :profissionais, :telefone, :string
  ```
  (fica nullable no banco — sem `NOT NULL`, porque não há valor real para
  colocar nos registros antigos). No modelo, a obrigatoriedade é só para novos
  cadastros, escopada com `on: :create` para não invalidar retroativamente
  quem já existe sem telefone nem exigir dado fabricado:
  ```ruby
  validates :telefone, on: :create,
    presence: { message: "não pode ficar em branco" },
    format: { with: /\A\d{10,11}\z/, message: "deve ter 10 ou 11 dígitos" }
  ```
  (`Profissional.new(...).valid?` usa o contexto `:create` por padrão para um
  registro novo, então os testes do Passo 1 continuam válidos sem mudança).
  Depois de criar a migração, rodar `bin/rails db:migrate` (ambiente de
  desenvolvimento) — isso atualiza `db/schema.rb`, que é o que o
  `maintain_test_schema!` do `rails_helper.rb` usa para sincronizar o banco de
  teste antes do Passo 4; sem isso o RSpec aborta com migração pendente em vez
  de exercitar a validação. Reversível: `remove_column` desfaz a única
  migração, sem estado intermediário.
- Passo 4: rodar o teste — espera PASSA
- Passo 5: commit

### Tarefa 2: Campo no formulário e exibição no perfil
**Files:** Modify `app/views/profissionais/_form.html.erb`, `app/views/profissionais/show.html.erb`, `app/controllers/profissionais_controller.rb`; Test `spec/system/cadastro_spec.rb`
- Passo 1: escrever os testes de sistema que falham (cobrindo os dois critérios
  de aceite da issue: erro sem telefone, e exibição com telefone válido). A
  mensagem esperada no teste de erro é a string literal que a Tarefa 1 definiu
  em `message:` no `validates` — não o texto default do Rails para `presence`
  (esse muda com o locale configurado na app; o nosso não, porque não vem do
  Rails, vem do código que a Tarefa 1 escreveu)
```ruby
it "mostra erro ao cadastrar sem telefone" do
  visit new_profissional_path
  fill_in "Nome", with: "Ana"
  fill_in "Email", with: "ana@exemplo.com"
  click_button "Salvar"
  expect(page).to have_content("Telefone não pode ficar em branco")
end

it "exibe o telefone no perfil apos cadastro" do
  visit new_profissional_path
  fill_in "Nome", with: "Ana"
  fill_in "Email", with: "ana@exemplo.com"
  fill_in "Telefone", with: "11987654321"
  click_button "Salvar"
  expect(page).to have_content("11987654321")
end
```
- Passo 2: rodar — espera FALHA nos dois
- Passo 3: o teste de erro do Passo 1 só passa se a página realmente mostrar
  as mensagens de validação depois de um `save` que falha — isso precisa de
  três peças, não só do campo:
  1. No form (`_form.html.erb`), antes dos campos, um bloco que já não existe
     hoje:
     ```erb
     <% if @profissional.errors.any? %>
       <ul>
         <% @profissional.errors.full_messages.each do |msg| %>
           <li><%= msg %></li>
         <% end %>
       </ul>
     <% end %>
     ```
     e os campos do telefone: `f.label :telefone, "Telefone"` e
     `f.text_field :telefone` (o label "Telefone" é o que os testes usam em
     `fill_in`).
  2. No controller, a `create` precisa **re-renderizar** o form quando o
     `save` falha, em vez de só redirecionar no caminho feliz:
     ```ruby
     def create
       @profissional = Profissional.new(profissional_params)
       if @profissional.save
         redirect_to @profissional
       else
         render :new, status: :unprocessable_entity
       end
     end

     private

     def profissional_params
       params.require(:profissional).permit(:nome, :email, :telefone)
     end
     ```
  3. No show, `<%= @profissional.telefone %>` junto dos campos de nome e
     e-mail já exibidos.
- Passo 4: rodar — espera PASSA
- Passo 5: commit

## Nota de cobertura

Os testes da Tarefa 1 asseguram também a rejeição de telefone contendo letras,
além da presença e do formato de 10 ou 11 dígitos.
